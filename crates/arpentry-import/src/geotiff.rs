//! Importing rasters: the ground where they reach a level, as areas.

// A position in the mosaic is an `i64`, so that a window may reach outside it, and a side of
// a block or a tap of the blur a `usize`. Every conversion between them follows a clip to the
// mosaic, whose sides are sums of `u32`, and the one from `f64` rounds a count of pixels.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use arpentry_collection::{CollectionWriter, Feature, Tags, Zooms, mercator};
use arpentry_dem::geotiff::{Crs, GeoTiff};
use arpentry_dem::{Grid, contour_polygons};
use arpentry_generalize::simplify;
use geo::{Coord, Geometry, MapCoords, Polygon};
use rayon::prelude::*;

use crate::{ImportError, ImportSummary, stored};

/// The side of the squares the mosaic is traced in, in pixels: large enough that few areas
/// are cut by an edge, small enough that a square per core is a few tens of megabytes.
const BLOCK: i64 = 2048;

/// The standard deviation of the blur the outline is traced through, in pixels. One pixel
/// rounds the corners of the pixels away and keeps an area three pixels across, which a
/// wider blur would dissolve.
const SIGMA: f64 = 1.0;

/// How far the blur reaches, in pixels: three standard deviations, past which a pixel weighs
/// under a hundredth of the one at the centre.
const REACH: i64 = 3;

/// How far simplification may move an outline, in pixels: under what the raster resolves, and
/// a third of the vertices marching squares leaves on a smooth edge.
const TOLERANCE: f64 = 0.4;

/// How many squares are traced before their areas are written, which bounds what is held in
/// memory whatever the size of the mosaic.
const BATCH: usize = 256;

/// Reads the ground where the rasters reach `level` into the collection `name` in `data`, as
/// areas without tags.
///
/// The files are read as one raster cut into pieces: GeoTIFFs of one band, north up, in
/// degrees or in Web Mercator, all on the same grid of pixels, as the tiles of a published
/// mosaic are. An area that crosses from one file into the next is traced across them, and
/// where no file lies the raster is below every level. A pixel of no data is too.
///
/// The outline is smooth rather than the edges of the pixels: the pixels at or above the
/// level are blurred over a pixel and the outline traced where half the weight is inside,
/// so a single pixel standing alone is dropped and an area three pixels across is kept. It
/// is traced in squares, and an area a square's edge cuts is stored as the pieces on either
/// side, which meet along the edge.
///
/// Each area is stored under its position among those written, which is the same from one
/// run to the next.
///
/// # Errors
///
/// [`ImportError::GeoTiff`] for a file that cannot be read or is in no coordinate system
/// this reads; [`ImportError::Misaligned`] for a file whose pixels are not on the grid of the
/// first; [`ImportError::Collection`] if the collection cannot be written.
pub fn import_geotiff(
    files: &[PathBuf],
    level: f64,
    name: &str,
    data: &Path,
) -> Result<ImportSummary, ImportError> {
    let mosaic = Mosaic::open(files)?;
    let blocks: Vec<(i64, i64)> = mosaic.blocks().into_iter().collect();

    let mut writer = CollectionWriter::create(&data.join(name))?;
    let mut summary = ImportSummary::default();
    let mut position = 0u64;
    for batch in blocks.chunks(BATCH) {
        let traced: Vec<Vec<Polygon<f64>>> = batch
            .par_iter()
            .map_init(HashMap::new, |readers, &block| {
                mosaic.trace(readers, block, level)
            })
            .collect::<Result<_, ImportError>>()?;
        for polygon in traced.into_iter().flatten() {
            let Some(geometry) = stored(Geometry::Polygon(polygon)) else {
                summary.skip("areas that enclose nothing", 1);
                continue;
            };
            let feature = Feature {
                zooms: Zooms::ALL,
                tags: Tags::default(),
                geometry,
            };
            writer.add(position, &feature)?;
            position += 1;
        }
    }
    let collection = writer.finish(None)?;
    summary
        .collections
        .push((name.to_owned(), collection.len() as u64));
    Ok(summary)
}

/// Files read as one raster: where each lies on a grid of pixels they share.
struct Mosaic {
    /// The north-west corner of the pixel at `(0, 0)`, in the files' coordinates.
    origin: Coord<f64>,
    /// The width and the height of a pixel, in the files' coordinates.
    pixel: Coord<f64>,
    crs: Crs,
    pieces: Vec<Piece>,
}

/// One file of a mosaic, and the pixels of the mosaic it holds.
struct Piece {
    path: PathBuf,
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

/// The open files of a mosaic, by their position among its pieces: one set per thread,
/// since a reader holds one position in its file.
type Readers = HashMap<usize, GeoTiff>;

impl Mosaic {
    /// Reads where each file lies. The first file gives the size of a pixel and the
    /// coordinate system, and the others have to agree with it.
    fn open(files: &[PathBuf]) -> Result<Self, ImportError> {
        let mut placed = Vec::with_capacity(files.len());
        for path in files {
            let file = GeoTiff::open(path)?;
            placed.push((path, file.bounds(), file.width(), file.height(), file.crs()));
        }
        let Some(&(_, first, width, height, crs)) = placed.first() else {
            return Ok(Self {
                origin: Coord { x: 0.0, y: 0.0 },
                pixel: Coord { x: 1.0, y: 1.0 },
                crs: Crs::WebMercator,
                pieces: Vec::new(),
            });
        };
        let pixel = Coord {
            x: first.width() / f64::from(width),
            y: first.height() / f64::from(height),
        };
        let origin = Coord {
            x: placed
                .iter()
                .map(|(_, bounds, ..)| bounds.min().x)
                .fold(f64::INFINITY, f64::min),
            y: placed
                .iter()
                .map(|(_, bounds, ..)| bounds.max().y)
                .fold(f64::NEG_INFINITY, f64::max),
        };

        let mut pieces = Vec::with_capacity(placed.len());
        for (path, bounds, width, height, its_crs) in placed {
            // In pixels from the origin, which a file on the grid is a whole number of.
            let x = (bounds.min().x - origin.x) / pixel.x;
            let y = (origin.y - bounds.max().y) / pixel.y;
            let across = bounds.width() / pixel.x;
            let down = bounds.height() / pixel.y;
            let on_grid = |value: f64, whole: f64| (value - whole).abs() < 0.01;
            if its_crs != crs
                || !on_grid(x, x.round())
                || !on_grid(y, y.round())
                || !on_grid(across, f64::from(width))
                || !on_grid(down, f64::from(height))
            {
                return Err(ImportError::Misaligned(path.clone()));
            }
            pieces.push(Piece {
                path: path.clone(),
                x: x.round() as i64,
                y: y.round() as i64,
                width: i64::from(width),
                height: i64::from(height),
            });
        }
        Ok(Self {
            origin,
            pixel,
            crs,
            pieces,
        })
    }

    /// The squares that hold a pixel of some file, each by its north-west pixel, in the order
    /// they are traced and written in.
    fn blocks(&self) -> BTreeSet<(i64, i64)> {
        let mut blocks = BTreeSet::new();
        for piece in &self.pieces {
            for y in piece.y.div_euclid(BLOCK)..=(piece.y + piece.height - 1).div_euclid(BLOCK) {
                for x in piece.x.div_euclid(BLOCK)..=(piece.x + piece.width - 1).div_euclid(BLOCK) {
                    blocks.insert((y * BLOCK, x * BLOCK));
                }
            }
        }
        blocks
    }

    /// The areas at or above `level` within one square, in Web Mercator.
    ///
    /// The square is traced between the centres of its pixels and those of the first row
    /// and column of the next, so two neighbours trace the line they share from the same
    /// samples and their pieces meet on it.
    fn trace(
        &self,
        readers: &mut Readers,
        (y, x): (i64, i64),
        level: f64,
    ) -> Result<Vec<Polygon<f64>>, ImportError> {
        let side = (BLOCK + 1 + 2 * REACH) as usize;
        let Some(inside) = self.at_or_above(readers, x - REACH, y - REACH, side, level)? else {
            return Ok(Vec::new());
        };
        let blurred = blur(&inside, side);

        let samples = (BLOCK + 1) as usize;
        let project = self.projection();
        let (origin, pixel) = (self.origin, self.pixel);
        // The sample at `(i, j)` of the square is the centre of a pixel of the mosaic.
        let place = move |at: Coord<f64>| {
            project(Coord {
                x: origin.x + (x as f64 + at.x + 0.5) * pixel.x,
                y: origin.y - (y as f64 + at.y + 0.5) * pixel.y,
            })
        };
        let traced = contour_polygons(&Grid::from_vec(samples, samples, blurred), &[0.5]);
        Ok(traced
            .into_iter()
            .flatten()
            .filter_map(|polygon| match simplify(&polygon.into(), TOLERANCE)? {
                Geometry::Polygon(polygon) => Some(polygon.map_coords(place)),
                _ => None,
            })
            .collect())
    }

    /// Which pixels of a square window are at or above `level`, one in a row after the
    /// other, or `None` when none is: most of a mosaic of the land is sea or bare ground.
    fn at_or_above(
        &self,
        readers: &mut Readers,
        x: i64,
        y: i64,
        side: usize,
        level: f64,
    ) -> Result<Option<Vec<bool>>, ImportError> {
        let end = side as i64;
        let mut inside = vec![false; side * side];
        let mut any = false;
        for (index, piece) in self.pieces.iter().enumerate() {
            let apart = piece.x >= x + end
                || piece.x + piece.width <= x
                || piece.y >= y + end
                || piece.y + piece.height <= y;
            if apart {
                continue;
            }
            let reader = match readers.entry(index) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(GeoTiff::open(&piece.path)?)
                }
            };
            // Outside the file the window reads as not a number, which is below any level.
            let window = reader.read(x - piece.x, y - piece.y, side, side)?;
            for (cell, value) in inside.iter_mut().zip(window.values()) {
                if *value >= level {
                    *cell = true;
                    any = true;
                }
            }
        }
        Ok(any.then_some(inside))
    }

    /// From the files' coordinates to Web Mercator, which is what a collection stores.
    fn projection(&self) -> fn(Coord<f64>) -> Coord<f64> {
        match self.crs {
            Crs::WebMercator => |coord| coord,
            Crs::Geographic => |coord| Coord::from(mercator::from_degrees(coord.x, coord.y)),
        }
    }
}

/// The share of the weight around each pixel that is inside, for the pixels `REACH` or more
/// from the edge of a square window of `side` pixels: a Gaussian blur, one axis and then
/// the other.
fn blur(inside: &[bool], side: usize) -> Vec<f64> {
    let reach = REACH as usize;
    let kernel: Vec<f64> = {
        let weights: Vec<f64> = (-REACH..=REACH)
            .map(|offset| (-((offset * offset) as f64) / (2.0 * SIGMA * SIGMA)).exp())
            .collect();
        let total: f64 = weights.iter().sum();
        weights.iter().map(|weight| weight / total).collect()
    };
    let inner = side - 2 * reach;

    // Along the rows, for every row and the columns that are kept.
    let mut rows = vec![0.0; side * inner];
    for (row, out) in inside.chunks_exact(side).zip(rows.chunks_exact_mut(inner)) {
        for (column, value) in out.iter_mut().enumerate() {
            *value = kernel
                .iter()
                .zip(&row[column..=column + 2 * reach])
                .map(|(weight, &cell)| if cell { *weight } else { 0.0 })
                .sum();
        }
    }
    // And down the columns, for the rows that are kept.
    let mut blurred = vec![0.0; inner * inner];
    for (row, out) in blurred.chunks_exact_mut(inner).enumerate() {
        for (tap, weight) in kernel.iter().enumerate() {
            let above = &rows[(row + tap) * inner..(row + tap + 1) * inner];
            for (value, sample) in out.iter_mut().zip(above) {
                *value += weight * sample;
            }
        }
    }
    blurred
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use arpentry_collection::Collection;
    use geo::{Area, BoundingRect};
    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;

    use super::*;

    /// The size of a pixel of the test rasters, in metres.
    const PIXEL: f64 = 2.0;

    /// Writes a Web Mercator raster of `side` pixels a side whose north-west corner is at
    /// `(west, north)`, each pixel given by its column and row.
    fn raster(path: &Path, west: f64, north: f64, side: u32, value: impl Fn(u32, u32) -> u8) {
        let mut encoder = TiffEncoder::new(File::create(path).unwrap()).unwrap();
        let mut image = encoder.new_image::<colortype::Gray8>(side, side).unwrap();
        let tags = image.encoder();
        tags.write_tag(
            Tag::ModelTiepointTag,
            &[0.0, 0.0, 0.0, west, north, 0.0][..],
        )
        .unwrap();
        tags.write_tag(Tag::ModelPixelScaleTag, &[PIXEL, PIXEL, 0.0][..])
            .unwrap();
        // Version 1.1.0, three keys: projected model, pixel is area, Web Mercator.
        tags.write_tag(
            Tag::GeoKeyDirectoryTag,
            &[
                1u16, 1, 0, 3, 1024, 0, 1, 1, 1025, 0, 1, 1, 3072, 0, 1, 3857,
            ][..],
        )
        .unwrap();
        let data: Vec<u8> = (0..side * side)
            .map(|i| value(i % side, i / side))
            .collect();
        image.write_data(&data).unwrap();
    }

    /// Ten where a pixel's centre is within `radius` pixels of `(x, y)`, counted in pixels
    /// from `west`, and nothing elsewhere.
    fn disc(west: u32, x: f64, y: f64, radius: f64) -> impl Fn(u32, u32) -> u8 {
        move |column, row| {
            let dx = f64::from(west + column) + 0.5 - x;
            let dy = f64::from(row) + 0.5 - y;
            if dx.hypot(dy) <= radius { 10 } else { 0 }
        }
    }

    fn areas(data: &Path) -> Vec<Geometry<f64>> {
        let collection = Collection::open(&data.join("high")).unwrap();
        collection
            .iter()
            .map(|feature| feature.geometry())
            .collect()
    }

    #[test]
    fn an_area_at_the_level_is_traced_round() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.tif");
        raster(&file, 1000.0, 5000.0, 64, disc(0, 32.0, 32.0, 10.0));
        let summary = import_geotiff(&[file], 3.0, "high", dir.path()).unwrap();
        assert_eq!(summary.collections, [("high".to_owned(), 1)]);

        let areas = areas(dir.path());
        let expected = std::f64::consts::PI * 100.0 * PIXEL * PIXEL;
        let area = areas[0].unsigned_area();
        assert!((area - expected).abs() < 0.05 * expected, "{area}");
        // Around the disc's centre, 32 pixels east and south of the corner.
        let bounds = areas[0].bounding_rect().unwrap();
        let centre = bounds.center();
        assert!((centre.x - 1064.0).abs() < 1.0 && (centre.y - 4936.0).abs() < 1.0);
        assert!((bounds.width() - 40.0).abs() < 3.0);
    }

    #[test]
    fn an_area_across_two_files_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let (west, east) = (dir.path().join("west.tif"), dir.path().join("east.tif"));
        raster(&west, 0.0, 5000.0, 64, disc(0, 64.0, 32.0, 10.0));
        raster(&east, 128.0, 5000.0, 64, disc(64, 64.0, 32.0, 10.0));
        import_geotiff(&[west, east], 3.0, "high", dir.path()).unwrap();

        let areas = areas(dir.path());
        assert_eq!(areas.len(), 1);
        let expected = std::f64::consts::PI * 100.0 * PIXEL * PIXEL;
        assert!((areas[0].unsigned_area() - expected).abs() < 0.05 * expected);
    }

    #[test]
    fn a_pixel_alone_and_a_level_not_reached_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.tif");
        raster(
            &file,
            0.0,
            0.0,
            32,
            |x, y| if (x, y) == (16, 16) { 10 } else { 2 },
        );
        let summary = import_geotiff(&[file], 3.0, "high", dir.path()).unwrap();
        assert_eq!(summary.collections, [("high".to_owned(), 0)]);
    }

    #[test]
    fn no_file_is_an_empty_collection() {
        let dir = tempfile::tempdir().unwrap();
        let summary = import_geotiff(&[], 3.0, "high", dir.path()).unwrap();
        assert_eq!(summary.collections, [("high".to_owned(), 0)]);
    }

    #[test]
    fn a_file_off_the_grid_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.tif"), dir.path().join("b.tif"));
        raster(&a, 0.0, 0.0, 16, |_, _| 0);
        raster(&b, 33.0, 0.0, 16, |_, _| 0);
        let error = import_geotiff(&[a, b.clone()], 3.0, "high", dir.path()).unwrap_err();
        assert!(matches!(error, ImportError::Misaligned(path) if path == b));
    }
}
