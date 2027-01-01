//! Writing an archive.
//!
//! Ported from `PMTilesWriter.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;

use crate::directory::Directories;
use crate::header::{self, Layout};
use crate::{
    Bounds, Center, Compression, Entry, Error, Header, Result, TileCoord, TileId, TileType,
};

/// A reader that fetches the first 16 KB of an archive gets the header and, with any
/// luck, the whole root directory. Sizing the root to what is left of that budget is
/// what makes an archive usable over the network.
const ROOT_BUDGET: usize = 16384 - header::LENGTH;

/// Writes tiles and metadata to an archive.
///
/// Tiles are staged in a temporary file beside the archive as they arrive, because the
/// header that opens the archive can only be filled in once the size of every other
/// section is known. [`finish`](Self::finish) assembles the archive and renames it into
/// place, so a reader watching the path never sees half of one; a writer dropped before
/// that leaves nothing behind.
///
/// Tiles are stored as given, and [`set_tile_compression`](Self::set_tile_compression)
/// declares how they were compressed; [`Compression::compress`] is there for a producer
/// that has raw tiles. Repeated contents are stored once, and a run of consecutive tiles
/// sharing one blob is one directory entry, so an ocean costs an archive almost nothing.
///
/// ```no_run
/// use arpentry_pmtiles::{Compression, TileCoord, TileType, Writer};
///
/// # fn main() -> arpentry_pmtiles::Result<()> {
/// let mut writer = Writer::create("out.pmtiles")?;
/// writer.set_tile_type(TileType::Png);
/// writer.set_tile_compression(Compression::None);
/// writer.set_metadata(r#"{"name":"relief"}"#);
/// for coord in [TileCoord::new(0, 0, 0), TileCoord::new(1, 0, 0)].into_iter().flatten() {
///     writer.add_tile(coord, &[/* a PNG */])?;
/// }
/// writer.finish()?;
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Writer {
    path: PathBuf,
    tiles: BufWriter<NamedTempFile>,
    tile_data_length: u64,
    entries: Vec<Entry>,
    /// The offset of every distinct blob, by the hash of its bytes. At 128 bits a
    /// collision is not a case to handle.
    contents: HashMap<u128, u64>,
    addressed_tiles: u64,
    /// Whether every tile so far arrived in tile id order. Once one does not, the tile
    /// data is no longer laid out by id, and the entries are sorted before the
    /// directories are built.
    clustered: bool,
    coverage: Coverage,
    tile_type: TileType,
    tile_compression: Compression,
    internal_compression: Compression,
    metadata: String,
    bounds: Option<Bounds>,
    center: Option<Center>,
}

impl Writer {
    /// Creates a writer for an archive of gzipped vector tiles at `path`.
    ///
    /// # Errors
    ///
    /// Fails if the temporary file beside the archive cannot be created.
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let tiles = NamedTempFile::with_prefix_in("tiles-", parent(&path))?;
        Ok(Writer {
            path,
            tiles: BufWriter::new(tiles),
            tile_data_length: 0,
            entries: Vec::new(),
            contents: HashMap::new(),
            addressed_tiles: 0,
            clustered: true,
            coverage: Coverage::default(),
            tile_type: TileType::Mvt,
            tile_compression: Compression::Gzip,
            internal_compression: Compression::Gzip,
            metadata: String::from("{}"),
            bounds: None,
            center: None,
        })
    }

    /// Declares the format of the tiles.
    pub fn set_tile_type(&mut self, tile_type: TileType) {
        self.tile_type = tile_type;
    }

    /// Declares how the tiles handed to [`add_tile`](Self::add_tile) are compressed.
    pub fn set_tile_compression(&mut self, compression: Compression) {
        self.tile_compression = compression;
    }

    /// Sets the compression applied to the directories and the metadata.
    pub fn set_internal_compression(&mut self, compression: Compression) {
        self.internal_compression = compression;
    }

    /// Sets the JSON metadata describing the tileset, which the specification requires
    /// to be an object.
    pub fn set_metadata(&mut self, json: impl Into<String>) {
        self.metadata = json.into();
    }

    /// Sets the bounds written to the header, instead of the extent of the tiles added.
    pub fn set_bounds(&mut self, bounds: Bounds) {
        self.bounds = Some(bounds);
    }

    /// Sets the view a viewer should open the archive at, instead of the middle of the
    /// bounds at the lowest zoom.
    pub fn set_center(&mut self, center: Center) {
        self.center = Some(center);
    }

    /// Adds a tile, compressed as declared.
    ///
    /// Tiles may arrive in any order, but only tiles added in [`TileId`] order make a
    /// clustered archive, which is the layout a reader can fetch a viewport from in few
    /// requests.
    ///
    /// # Errors
    ///
    /// [`Error::DuplicateTile`] if the tile was already added, and [`Error::Io`] if the
    /// staging file cannot be written. A duplicate added out of order is only caught by
    /// [`finish`](Self::finish).
    pub fn add_tile(&mut self, coord: TileCoord, tile: &[u8]) -> Result<()> {
        let tile_id = TileId::from(coord);
        self.addressed_tiles += 1;
        self.coverage.add(coord);

        let hash = xxhash_rust::xxh3::xxh3_128(tile);
        let offset = match self.contents.entry(hash) {
            std::collections::hash_map::Entry::Occupied(known) => *known.get(),
            std::collections::hash_map::Entry::Vacant(new) => {
                self.tiles.write_all(tile)?;
                let offset = self.tile_data_length;
                self.tile_data_length += tile.len() as u64;
                *new.insert(offset)
            }
        };
        let entry = Entry::tile(tile_id, offset, tile.len() as u64);

        if self
            .entries
            .last()
            .is_some_and(|last| tile_id < last.tile_id())
        {
            self.clustered = false;
            self.entries.push(entry);
            return Ok(());
        }
        append(&mut self.entries, entry)
    }

    /// Assembles the archive at its path.
    ///
    /// # Errors
    ///
    /// [`Error::DuplicateTile`] if a tile was added twice, [`Error::UnsupportedCompression`]
    /// if the internal compression is one this build cannot apply, and [`Error::Io`] if
    /// the archive cannot be written.
    pub fn finish(mut self) -> Result<()> {
        self.tiles.flush()?;
        if !self.clustered {
            let mut unsorted = std::mem::take(&mut self.entries);
            unsorted.sort_by_key(Entry::tile_id);
            for entry in unsorted {
                append(&mut self.entries, entry)?;
            }
        }

        let directories =
            Directories::build(&self.entries, ROOT_BUDGET, self.internal_compression)?;
        let metadata = self
            .internal_compression
            .compress(self.metadata.as_bytes())?;
        let layout = Layout::contiguous(
            directories.root.len() as u64,
            metadata.len() as u64,
            directories.leaves.len() as u64,
            self.tile_data_length,
        );
        let bounds = self.bounds.unwrap_or_else(|| self.coverage.bounds());
        let header = Header {
            tile_type: self.tile_type,
            tile_compression: self.tile_compression,
            internal_compression: self.internal_compression,
            min_zoom: self.coverage.min_zoom,
            max_zoom: self.coverage.max_zoom,
            bounds,
            center: self.center.unwrap_or(Center {
                zoom: self.coverage.min_zoom,
                lon: f64::midpoint(bounds.min_lon, bounds.max_lon),
                lat: f64::midpoint(bounds.min_lat, bounds.max_lat),
            }),
            clustered: self.clustered,
            addressed_tiles: self.addressed_tiles,
            tile_entries: self.entries.len() as u64,
            tile_contents: self.contents.len() as u64,
        };

        let archive = NamedTempFile::with_prefix_in("archive-", parent(&self.path))?;
        let mut out = BufWriter::new(archive);
        out.write_all(&header::encode(&header, &layout))?;
        out.write_all(&directories.root)?;
        out.write_all(&metadata)?;
        out.write_all(&directories.leaves)?;
        let mut archive = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        let mut tiles: File = self
            .tiles
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?
            .into_file();
        tiles.rewind()?;
        io::copy(&mut tiles, archive.as_file_mut())?;
        archive.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }
}

/// Adds an entry after the last one, extending that one's run when the new entry
/// continues it.
///
/// Requires the entries in tile id order, which is what makes an overlap a duplicate.
fn append(entries: &mut Vec<Entry>, entry: Entry) -> Result<()> {
    if let Some(last) = entries.last_mut() {
        if entry.tile_id().get() < last.end() {
            return Err(Error::DuplicateTile(TileCoord::from(entry.tile_id())));
        }
        if last.extends_to(&entry) {
            last.extend(entry.run_length());
            return Ok(());
        }
    }
    entries.push(entry);
    Ok(())
}

/// The directory an archive is written in, which the staging files share so that
/// assembling it is a copy within one filesystem.
fn parent(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// What the tiles added so far cover, kept as fractions of the world so that a tile at
/// any zoom updates it with the same arithmetic.
#[derive(Debug)]
struct Coverage {
    min_zoom: u8,
    max_zoom: u8,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
    empty: bool,
}

impl Default for Coverage {
    fn default() -> Self {
        Coverage {
            min_zoom: 0,
            max_zoom: 0,
            min_x: 0.0,
            min_y: 0.0,
            max_x: 1.0,
            max_y: 1.0,
            empty: true,
        }
    }
}

impl Coverage {
    fn add(&mut self, coord: TileCoord) {
        #[expect(clippy::cast_precision_loss, reason = "tile counts are below 2^27")]
        let size = (1u64 << coord.z()) as f64;
        let (x, y) = (f64::from(coord.x()), f64::from(coord.y()));
        if self.empty {
            self.empty = false;
            (self.min_zoom, self.max_zoom) = (coord.z(), coord.z());
            (self.min_x, self.max_x) = (x / size, (x + 1.0) / size);
            (self.min_y, self.max_y) = (y / size, (y + 1.0) / size);
            return;
        }
        self.min_zoom = self.min_zoom.min(coord.z());
        self.max_zoom = self.max_zoom.max(coord.z());
        self.min_x = self.min_x.min(x / size);
        self.max_x = self.max_x.max((x + 1.0) / size);
        self.min_y = self.min_y.min(y / size);
        self.max_y = self.max_y.max((y + 1.0) / size);
    }

    /// The covered extent in degrees: the inverse of the Web Mercator tiling.
    fn bounds(&self) -> Bounds {
        let lon = |x: f64| x * 360.0 - 180.0;
        let lat = |y: f64| {
            (std::f64::consts::PI * (1.0 - 2.0 * y))
                .sinh()
                .atan()
                .to_degrees()
        };
        Bounds {
            min_lon: lon(self.min_x),
            min_lat: lat(self.max_y),
            max_lon: lon(self.max_x),
            max_lat: lat(self.min_y),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_of_nothing_is_the_world() {
        let bounds = Coverage::default().bounds();
        assert!((bounds.min_lon - Bounds::WORLD.min_lon).abs() < 1e-9);
        assert!((bounds.min_lat - Bounds::WORLD.min_lat).abs() < 1e-6);
        assert!((bounds.max_lon - Bounds::WORLD.max_lon).abs() < 1e-9);
        assert!((bounds.max_lat - Bounds::WORLD.max_lat).abs() < 1e-6);
    }

    #[test]
    fn coverage_follows_the_tiles() {
        let mut coverage = Coverage::default();
        // The north-west quarter of the world, then the eastern half of it at zoom 2.
        coverage.add(TileCoord::new(1, 0, 0).unwrap());
        coverage.add(TileCoord::new(2, 2, 0).unwrap());
        assert_eq!((coverage.min_zoom, coverage.max_zoom), (1, 2));
        let bounds = coverage.bounds();
        assert!((bounds.min_lon - -180.0).abs() < 1e-9);
        assert!((bounds.max_lon - 90.0).abs() < 1e-9);
        assert!((bounds.min_lat - 0.0).abs() < 1e-9);
        assert!((bounds.max_lat - 85.051_129).abs() < 1e-6);
    }
}
