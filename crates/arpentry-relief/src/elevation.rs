//! Reading elevation over a map tile from an archive of terrain tiles.
//!
//! An archive such as Mapterhorn's holds elevation as images: a pixel is an elevation in
//! the Terrarium encoding, a tile is a few hundred of them on a side, and a zoom level is a
//! pyramid of them over the world. What a tracer wants is a grid of samples over one map
//! tile and a border around it, at the resolution it will trace. [`Elevation::grid`] reads
//! that grid: it picks the level whose pixels are at least as fine as the samples asked
//! for, decodes the tiles the grid falls on, and interpolates between their pixels.

// Pixel positions are `i64` so that a grid may reach past the edge of the world, and every
// conversion back follows a clamp or a wrap into a tile, whose side is a `usize`. The
// conversions to `f64` are of pixel positions, far below 2^53.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use anyhow::{Context, Result, ensure};
use arpentry_dem::{Encoding, Grid};
use arpentry_pmtiles::{Bounds, Reader, TileCoord, TileType};

/// How many decoded tiles are kept.
///
/// A tile of 512 pixels is 2 MiB as `f64`, so this is half a gigabyte at most. The grids
/// being read at once fall on a few tiles each, and map tiles are traced in an order that
/// keeps neighbours together, but a core is at most a few dozen map tiles ahead of
/// another and a row of map tiles is hundreds long: this many is what it takes for each
/// tile to be decoded once for the map tiles it serves, rather than once per core.
const CACHED_TILES: usize = 256;

/// An archive of Terrarium tiles, read as elevation.
///
/// Every method takes `&self`: the tracers of many map tiles read one archive at once, and
/// the tiles they decode are shared through a cache.
pub(crate) struct Elevation {
    archive: Reader,
    /// The side of a tile of the archive, in pixels: read from its first tile, since an
    /// archive does not state it.
    tile_size: usize,
    attribution: Option<String>,
    cache: Mutex<Cache>,
}

impl Elevation {
    /// Opens an archive of Terrarium tiles, encoded as PNG or WebP.
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let archive =
            Reader::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        let header = archive.header();
        let first = archive
            .entries()
            .next()
            .context("the archive holds no tiles")??;
        let tile = decode(
            header.tile_type,
            &archive.tile_data(&first)?,
            header.tile_compression,
        )?;
        let tile_size = tile.width();
        ensure!(
            tile_size.is_power_of_two(),
            "the tiles of the archive are {tile_size} pixels on a side, not a power of two"
        );
        let attribution = serde_json::from_str::<serde_json::Value>(&archive.metadata()?)
            .ok()
            .and_then(|metadata| metadata.get("attribution")?.as_str().map(str::to_owned));
        Ok(Elevation {
            archive,
            tile_size,
            attribution,
            cache: Mutex::new(Cache::default()),
        })
    }

    /// The deepest zoom level the archive holds.
    pub(crate) fn max_zoom(&self) -> u8 {
        self.archive.header().max_zoom
    }

    /// The ground the archive covers, as its own header states it.
    pub(crate) fn bounds(&self) -> Bounds {
        self.archive.header().bounds
    }

    /// Whom the archive credits its elevation to, for an archive traced from it to carry on.
    pub(crate) fn attribution(&self) -> Option<&str> {
        self.attribution.as_deref()
    }

    /// How many pixels across a map tile at this zoom the archive has samples of its own
    /// for: a whole tile at its deepest level, and half as many for every level above it.
    ///
    /// Past that, a finer grid is interpolated from the same pixels, which a caller that
    /// traces the grid rather than displays it can tell.
    pub(crate) fn resolution(&self, zoom: u8) -> usize {
        let pixels = (self.tile_size as u64) << self.max_zoom();
        usize::try_from(pixels >> zoom).map_or(usize::MAX, |pixels| pixels.max(1))
    }

    /// The elevation over a map tile widened by a border, `size + 2 * border` samples on a
    /// side, in metres.
    ///
    /// Samples come from the level whose pixels are at least as fine as they are, up to
    /// the deepest the archive holds -- a coarser level would invent detail, a finer one
    /// would be read and thrown away -- and are interpolated bilinearly between pixel
    /// centres. Past the edge of the world the last row repeats, and the columns wrap
    /// around. A tile the archive does not hold is no data, not sea level: the samples
    /// over it are not a number.
    ///
    /// # Panics
    ///
    /// If `size` is not a power of two.
    pub(crate) fn grid(&self, coord: TileCoord, size: usize, border: usize) -> Result<Grid> {
        assert!(
            size.is_power_of_two(),
            "a tile of {size} samples is not a power of two"
        );
        let span = size + 2 * border;

        let zoom = (i32::from(coord.z()) + log2(size) - log2(self.tile_size))
            .clamp(0, i32::from(self.max_zoom())) as u8;
        // The world in source pixels, and how many of them one sample spans.
        let world = (self.tile_size as i64) << zoom;
        let scale = world as f64 / ((size as i64) << coord.z()) as f64;
        // The source pixel under the first sample. The half pixel either side is the
        // offset between a pixel's corner and its centre, which is what is sampled.
        let origin_x =
            ((i64::from(coord.x()) * size as i64 - border as i64) as f64 + 0.5) * scale - 0.5;
        let origin_y =
            ((i64::from(coord.y()) * size as i64 - border as i64) as f64 + 0.5) * scale - 0.5;

        let window = Window::open(self, zoom, world, (origin_x, origin_y), span, scale)?;
        Ok(Grid::from_fn(span, span, |i, j| {
            let x = origin_x + i as f64 * scale;
            let y = origin_y + j as f64 * scale;
            let (x0, y0) = (x.floor(), y.floor());
            let (fx, fy) = (x - x0, y - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let top = window.pixel(x0, y0) * (1.0 - fx) + window.pixel(x0 + 1, y0) * fx;
            let bottom = window.pixel(x0, y0 + 1) * (1.0 - fx) + window.pixel(x0 + 1, y0 + 1) * fx;
            top * (1.0 - fy) + bottom * fy
        }))
    }

    /// A decoded tile, from the cache or from the archive.
    ///
    /// The map tiles over one source tile are traced one after another, on as many
    /// cores, so several ask for the tile at once: the first to ask decodes it, and the
    /// others wait for that rather than decoding it again. A tile that fails to decode
    /// is reported by the core that decoded it, which ends the run; until then the cores
    /// waiting on it read it as a tile the archive does not hold.
    fn tile(&self, coord: TileCoord) -> Result<Arc<Tile>> {
        let tile = self.cache().claim(coord);
        let mut failure = None;
        tile.get_or_init(|| match self.decode(coord) {
            Ok(decoded) => decoded,
            Err(error) => {
                failure = Some(error);
                None
            }
        });
        match failure {
            Some(error) => {
                self.cache().forget(coord);
                Err(error)
            }
            None => Ok(tile),
        }
    }

    /// A tile decoded from the archive, or `None` where the archive holds none.
    fn decode(&self, coord: TileCoord) -> Result<Option<Grid>> {
        let header = self.archive.header();
        let Some(bytes) = self.archive.tile(coord)? else {
            return Ok(None);
        };
        let tile = decode(header.tile_type, &bytes, header.tile_compression)?;
        ensure!(
            tile.width() == self.tile_size,
            "tile {coord} is {} pixels on a side in an archive of {}",
            tile.width(),
            self.tile_size
        );
        Ok(Some(tile))
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A tile of the archive once decoded, `None` where the archive holds none; empty while
/// the core that claimed it is still decoding it.
type Tile = OnceLock<Option<Grid>>;

/// The tiles decoded most recently, by coordinate, each stamped with the read that last
/// asked for it.
#[derive(Default)]
struct Cache {
    tiles: HashMap<TileCoord, (Arc<Tile>, u64)>,
    reads: u64,
}

impl Cache {
    /// The tile at a coordinate, decoded or still being decoded, or a place for it.
    /// Asking for a tile keeps it; the tile read longest ago makes room when there is
    /// none.
    fn claim(&mut self, coord: TileCoord) -> Arc<Tile> {
        self.reads += 1;
        if let Some((tile, read)) = self.tiles.get_mut(&coord) {
            *read = self.reads;
            return Arc::clone(tile);
        }
        if self.tiles.len() >= CACHED_TILES {
            let oldest = self
                .tiles
                .iter()
                .min_by_key(|(_, (_, read))| *read)
                .map(|(coord, _)| *coord)
                .expect("a full cache holds a tile");
            self.tiles.remove(&oldest);
        }
        let tile = Arc::new(Tile::new());
        self.tiles.insert(coord, (Arc::clone(&tile), self.reads));
        tile
    }

    fn forget(&mut self, coord: TileCoord) {
        self.tiles.remove(&coord);
    }
}

impl std::fmt::Debug for Elevation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Elevation")
            .field("tile_size", &self.tile_size)
            .field("max_zoom", &self.max_zoom())
            .finish_non_exhaustive()
    }
}

/// The source pixels one grid is read from, gathered once into a single buffer.
///
/// Every sample reads four pixels, and finding the tile of each -- through the cache, or
/// even arithmetically -- costs more than the reading. So the pixels the grid falls on are
/// copied out of their tiles row by row, once, and indexed directly after that. The
/// buffer also settles the edges of the world here rather than at every read: a row past
/// a pole repeats the nearest row inside it, a column past the antimeridian wraps around,
/// and a pixel of a tile the archive does not hold is not a number.
struct Window {
    pixels: Vec<f64>,
    /// The pixel of the level at the top-left corner of the buffer.
    min_x: i64,
    min_y: i64,
    width: usize,
}

impl Window {
    /// The pixels under `side` samples from `origin`, `scale` pixels apart.
    ///
    /// Bilinear interpolation reads the pixel below and to the right of the last sample,
    /// so the window is one pixel wider than the samples span.
    fn open(
        elevation: &Elevation,
        zoom: u8,
        world: i64,
        (origin_x, origin_y): (f64, f64),
        side: usize,
        scale: f64,
    ) -> Result<Self> {
        let tile_size = elevation.tile_size as i64;
        let tiles_across = world / tile_size;
        let span = (side - 1) as f64 * scale;
        let (min_x, max_x) = (
            origin_x.floor() as i64,
            (origin_x + span).floor() as i64 + 1,
        );
        let (min_y, max_y) = (
            origin_y.floor() as i64,
            (origin_y + span).floor() as i64 + 1,
        );
        let width = (max_x - min_x + 1) as usize;
        let height = (max_y - min_y + 1) as usize;
        let mut pixels = vec![f64::NAN; width * height];

        // The rows of the level the buffer reads, each clamped into the world, grouped by
        // the row of tiles they fall in; then every tile of that row the buffer crosses.
        let mut rows = (min_y..=max_y)
            .map(|y| (y, y.clamp(0, world - 1)))
            .peekable();
        while let Some(&(_, first)) = rows.peek() {
            let tile_y = first.div_euclid(tile_size);
            let mut buffer_rows = Vec::new();
            while let Some(&(y, source)) = rows.peek() {
                if source.div_euclid(tile_size) != tile_y {
                    break;
                }
                buffer_rows.push((y, source));
                rows.next();
            }
            for tile_x in min_x.div_euclid(tile_size)..=max_x.div_euclid(tile_size) {
                let coord =
                    TileCoord::new(zoom, tile_x.rem_euclid(tiles_across) as u32, tile_y as u32)
                        .expect("wrapped and clamped into the zoom");
                let tile = elevation.tile(coord)?;
                let Some(tile) = tile.get().expect("decoded before it is handed out") else {
                    continue;
                };
                let from = min_x.max(tile_x * tile_size);
                let to = max_x.min(tile_x * tile_size + tile_size - 1);
                let length = (to - from + 1) as usize;
                let column = (from - tile_x * tile_size) as usize;
                for &(y, source) in &buffer_rows {
                    let row = source.rem_euclid(tile_size) as usize * tile.width() + column;
                    let at = (y - min_y) as usize * width + (from - min_x) as usize;
                    pixels[at..at + length].copy_from_slice(&tile.values()[row..row + length]);
                }
            }
        }
        Ok(Window {
            pixels,
            min_x,
            min_y,
            width,
        })
    }

    /// The elevation at a pixel of the level, or not a number where the archive has none.
    /// The pixel must lie within the window.
    fn pixel(&self, x: i64, y: i64) -> f64 {
        self.pixels[(y - self.min_y) as usize * self.width + (x - self.min_x) as usize]
    }
}

/// Decodes a tile of the archive into the elevation of every pixel.
fn decode(
    tile_type: TileType,
    bytes: &[u8],
    compression: arpentry_pmtiles::Compression,
) -> Result<Grid> {
    let bytes = compression.decompress(bytes)?;
    Ok(arpentry_dem::terrain::decode(
        tile_type,
        &bytes,
        Encoding::Terrarium,
    )?)
}

/// The exponent of a power of two.
fn log2(power_of_two: usize) -> i32 {
    power_of_two.trailing_zeros() as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    /// The elevation the fixture holds at a pixel of its deepest level, whose pixel `0` is
    /// centred half a pixel in from the edge of the world.
    fn plane(x: f64, y: f64) -> f64 {
        let world = f64::from(fixture::TILE_SIZE << fixture::MAX_ZOOM);
        fixture::elevation((x + 0.5) / world, (y + 0.5) / world)
    }

    fn open(tile_type: TileType) -> (tempfile::TempDir, Elevation) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("plane.pmtiles");
        fixture::write(&path, tile_type, fixture::elevation);
        let elevation = Elevation::open(&path).unwrap();
        (directory, elevation)
    }

    #[test]
    fn reads_the_archive_and_its_first_tile() {
        for tile_type in [TileType::Png, TileType::Webp] {
            let (_directory, elevation) = open(tile_type);
            assert_eq!(elevation.tile_size, fixture::TILE_SIZE as usize);
            assert_eq!(elevation.max_zoom(), fixture::MAX_ZOOM);
            assert_eq!(elevation.attribution(), Some("a surface"));
            assert_eq!(elevation.resolution(3), 64);
            assert_eq!(elevation.resolution(1), 256);
            assert_eq!(elevation.resolution(20), 1);
        }
    }

    #[test]
    fn samples_pixels_of_the_matching_level() {
        let (_directory, elevation) = open(TileType::Webp);
        // A tile of 32 samples at zoom 2 has the pixels of zoom 1, whose world is 128
        // pixels; the grid starts two pixels before the tile, at pixel 30.
        let grid = elevation
            .grid(TileCoord::new(2, 1, 1).unwrap(), 32, 2)
            .unwrap();
        assert_eq!((grid.width(), grid.height()), (36, 36));
        for j in 0..36 {
            for i in 0..36 {
                let expected = plane(
                    ((30 + i) as f64 + 0.5) * 4.0 - 0.5,
                    ((30 + j) as f64 + 0.5) * 4.0 - 0.5,
                );
                let actual = grid[(i, j)];
                assert!(
                    (actual - expected).abs() < 0.02,
                    "({i}, {j}): {actual} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn interpolates_past_the_deepest_level() {
        let (_directory, elevation) = open(TileType::Png);
        // Zoom 4 is deeper than the archive, so the pixels of zoom 3 are read, two samples
        // to each, and the plane is interpolated exactly.
        let grid = elevation
            .grid(TileCoord::new(4, 2, 2).unwrap(), 64, 4)
            .unwrap();
        for j in 0..72 {
            for i in 0..72 {
                let expected = plane(61.75 + 0.5 * i as f64, 61.75 + 0.5 * j as f64);
                let actual = grid[(i, j)];
                assert!(
                    (actual - expected).abs() < 0.02,
                    "({i}, {j}): {actual} vs {expected}"
                );
            }
        }
    }

    #[test]
    #[allow(clippy::float_cmp)]
    fn repeats_the_poles_and_wraps_the_antimeridian() {
        let (_directory, elevation) = open(TileType::Png);
        let grid = elevation
            .grid(TileCoord::new(1, 0, 0).unwrap(), 64, 4)
            .unwrap();
        // The border above the world repeats the first row.
        assert_eq!(grid[(10, 0)], grid[(10, 4)]);
        // The border west of the world is the east of the world.
        let east = elevation
            .grid(TileCoord::new(1, 1, 0).unwrap(), 64, 4)
            .unwrap();
        assert_eq!(grid[(0, 10)], east[(64, 10)]);
    }
}
