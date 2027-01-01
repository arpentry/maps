//! The fixed-size header that opens an archive.
//!
//! The 127 bytes hold two kinds of fact. What the archive says about its tileset -- the
//! tile format, the codecs, the zoom range, the bounds -- is [`Header`], and is public.
//! Where its sections lie is [`Layout`], and stays inside the crate: it is the one
//! decision the reader and the writer share, and nothing else has a reason to know it.

use std::fmt;

use crate::{Compression, Error, MAX_ZOOM, Result};

/// The header occupies a fixed 127 bytes, so the root directory can always follow it.
pub(crate) const LENGTH: usize = 127;

/// Identifies the file as a PMTiles archive.
const MAGIC: &[u8; 7] = b"PMTiles";

/// The version of the specification this crate reads and writes.
const VERSION: u8 = 3;

/// Coordinates are stored as integers scaled by 1e7, about a centimetre.
const COORDINATE_SCALE: f64 = 1e7;

/// What an archive says about its tileset.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Header {
    /// The format of the tiles.
    pub tile_type: TileType,
    /// The compression applied to each tile.
    pub tile_compression: Compression,
    /// The compression applied to the directories and the metadata.
    pub internal_compression: Compression,
    /// The lowest zoom level the archive holds tiles at, [`MAX_ZOOM`] at most.
    pub min_zoom: u8,
    /// The highest zoom level the archive holds tiles at, [`MAX_ZOOM`] at most: a header
    /// that names a deeper one, where no tile has an id, is read as naming that.
    pub max_zoom: u8,
    /// The area the tiles cover.
    pub bounds: Bounds,
    /// Where a viewer should open the archive.
    pub center: Center,
    /// Whether the tile data is laid out in tile id order, which lets a reader coalesce
    /// neighbouring tiles into one range request.
    pub clustered: bool,
    /// The number of tiles the archive addresses, counting each tile of a run.
    pub addressed_tiles: u64,
    /// The number of directory entries that address tiles, after runs are collapsed.
    pub tile_entries: u64,
    /// The number of distinct tile contents stored, after repeats are deduplicated.
    pub tile_contents: u64,
}

/// A geographic extent, in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// The western edge.
    pub min_lon: f64,
    /// The southern edge.
    pub min_lat: f64,
    /// The eastern edge.
    pub max_lon: f64,
    /// The northern edge.
    pub max_lat: f64,
}

impl Bounds {
    /// The whole of the Web Mercator world.
    pub const WORLD: Bounds = Bounds {
        min_lon: -180.0,
        min_lat: -85.051_129,
        max_lon: 180.0,
        max_lat: 85.051_129,
    };
}

/// The view a viewer should open an archive at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Center {
    /// The zoom level.
    pub zoom: u8,
    /// The longitude, in degrees.
    pub lon: f64,
    /// The latitude, in degrees.
    pub lat: f64,
}

/// The format of the tiles in an archive.
///
/// The discriminant is the value stored in the header, so the variants are in the order
/// the specification numbers them and a new one may only be appended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TileType {
    /// The archive does not say.
    Unknown = 0,
    /// Mapbox Vector Tiles.
    Mvt = 1,
    /// PNG images.
    Png = 2,
    /// JPEG images.
    Jpeg = 3,
    /// WebP images.
    Webp = 4,
    /// AVIF images.
    Avif = 5,
}

impl TileType {
    fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => TileType::Unknown,
            1 => TileType::Mvt,
            2 => TileType::Png,
            3 => TileType::Jpeg,
            4 => TileType::Webp,
            5 => TileType::Avif,
            _ => return None,
        })
    }
}

impl fmt::Display for TileType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TileType::Unknown => "unknown",
            TileType::Mvt => "mvt",
            TileType::Png => "png",
            TileType::Jpeg => "jpeg",
            TileType::Webp => "webp",
            TileType::Avif => "avif",
        })
    }
}

/// Where the sections of an archive lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Layout {
    pub(crate) root: Section,
    pub(crate) metadata: Section,
    pub(crate) leaves: Section,
    pub(crate) tiles: Section,
}

impl Layout {
    /// The sections in the order the specification lists them, each starting where the
    /// one before ends.
    pub(crate) fn contiguous(root: u64, metadata: u64, leaves: u64, tiles: u64) -> Self {
        let root = Section {
            offset: LENGTH as u64,
            length: root,
        };
        let metadata = root.then(metadata);
        let leaves = metadata.then(leaves);
        let tiles = leaves.then(tiles);
        Layout {
            root,
            metadata,
            leaves,
            tiles,
        }
    }
}

/// A run of bytes in an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Section {
    pub(crate) offset: u64,
    pub(crate) length: u64,
}

impl Section {
    fn then(self, length: u64) -> Section {
        Section {
            offset: self.offset + self.length,
            length,
        }
    }
}

/// Writes a header as the bytes that open an archive.
pub(crate) fn encode(header: &Header, layout: &Layout) -> [u8; LENGTH] {
    let mut bytes = [0; LENGTH];
    let mut out = Out(&mut bytes);
    out.bytes(MAGIC);
    out.u8(VERSION);
    for section in [layout.root, layout.metadata, layout.leaves, layout.tiles] {
        out.u64(section.offset);
        out.u64(section.length);
    }
    out.u64(header.addressed_tiles);
    out.u64(header.tile_entries);
    out.u64(header.tile_contents);
    out.u8(u8::from(header.clustered));
    out.u8(header.internal_compression as u8);
    out.u8(header.tile_compression as u8);
    out.u8(header.tile_type as u8);
    out.u8(header.min_zoom);
    out.u8(header.max_zoom);
    out.degrees(header.bounds.min_lon);
    out.degrees(header.bounds.min_lat);
    out.degrees(header.bounds.max_lon);
    out.degrees(header.bounds.max_lat);
    out.u8(header.center.zoom);
    out.degrees(header.center.lon);
    out.degrees(header.center.lat);
    debug_assert!(out.0.is_empty());
    bytes
}

/// Reads the header from the start of an archive.
///
/// # Errors
///
/// [`Error::NotPmtiles`] when the bytes do not open with the whole magic,
/// [`Error::UnsupportedVersion`] for any version but 3, and [`Error::Malformed`] when the
/// header is truncated, or names a codec or tile type the specification does not.
pub(crate) fn decode(bytes: &[u8]) -> Result<(Header, Layout)> {
    if !bytes.starts_with(MAGIC) {
        return Err(Error::NotPmtiles);
    }
    let Some(bytes) = bytes.get(..LENGTH) else {
        return Err(Error::malformed("truncated header"));
    };
    let mut input = In(&bytes[MAGIC.len()..]);
    let version = input.u8();
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    let mut section = || Section {
        offset: input.u64(),
        length: input.u64(),
    };
    let layout = Layout {
        root: section(),
        metadata: section(),
        leaves: section(),
        tiles: section(),
    };
    let addressed_tiles = input.u64();
    let tile_entries = input.u64();
    let tile_contents = input.u64();
    let clustered = input.u8() == 1;
    let internal_compression = input.compression()?;
    let tile_compression = input.compression()?;
    let tile_type =
        TileType::from_byte(input.u8()).ok_or_else(|| Error::malformed("unknown tile type"))?;
    // No tile above the deepest zoom level has an id, so no archive holds one there; what
    // it does hold is read whatever its header claims.
    let min_zoom = input.u8().min(MAX_ZOOM);
    let max_zoom = input.u8().min(MAX_ZOOM);
    let bounds = Bounds {
        min_lon: input.degrees(),
        min_lat: input.degrees(),
        max_lon: input.degrees(),
        max_lat: input.degrees(),
    };
    let center = Center {
        zoom: input.u8(),
        lon: input.degrees(),
        lat: input.degrees(),
    };
    debug_assert!(input.0.is_empty());
    let header = Header {
        tile_type,
        tile_compression,
        internal_compression,
        min_zoom,
        max_zoom,
        bounds,
        center,
        clustered,
        addressed_tiles,
        tile_entries,
        tile_contents,
    };
    Ok((header, layout))
}

/// Little-endian fields written in order into a fixed buffer.
struct Out<'a>(&'a mut [u8]);

impl Out<'_> {
    fn bytes(&mut self, value: &[u8]) {
        let (head, tail) = std::mem::take(&mut self.0).split_at_mut(value.len());
        head.copy_from_slice(value);
        self.0 = tail;
    }

    fn u8(&mut self, value: u8) {
        self.bytes(&[value]);
    }

    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    /// Degrees, stored scaled to an integer. Truncated rather than rounded, as every other
    /// writer does, so that a round trip through them and through here agree.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "degrees times 1e7 fit an i32"
    )]
    fn degrees(&mut self, value: f64) {
        self.bytes(&((value * COORDINATE_SCALE) as i32).to_le_bytes());
    }
}

/// Little-endian fields read in order from a buffer known to be long enough.
struct In<'a>(&'a [u8]);

impl In<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, tail) = self.0.split_at(N);
        self.0 = tail;
        head.try_into().expect("split at N yields N bytes")
    }

    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }

    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }

    fn degrees(&mut self) -> f64 {
        f64::from(i32::from_le_bytes(self.take())) / COORDINATE_SCALE
    }

    fn compression(&mut self) -> Result<Compression> {
        Compression::from_byte(self.u8()).ok_or_else(|| Error::malformed("unknown compression"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header() -> Header {
        Header {
            tile_type: TileType::Png,
            tile_compression: Compression::None,
            internal_compression: Compression::Gzip,
            min_zoom: 2,
            max_zoom: 9,
            bounds: Bounds {
                min_lon: -10.5,
                min_lat: -20.25,
                max_lon: 30.125,
                max_lat: 40.0625,
            },
            center: Center {
                zoom: 4,
                lon: 1.5,
                lat: 2.5,
            },
            clustered: true,
            addressed_tiles: 100,
            tile_entries: 90,
            tile_contents: 80,
        }
    }

    #[test]
    fn round_trips() {
        let layout = Layout::contiguous(10, 20, 30, 40);
        let bytes = encode(&header(), &layout);
        assert_eq!(decode(&bytes).unwrap(), (header(), layout));
    }

    #[test]
    fn lays_sections_out_back_to_back() {
        let layout = Layout::contiguous(10, 20, 30, 40);
        assert_eq!(layout.root.offset, 127);
        assert_eq!(layout.metadata.offset, 137);
        assert_eq!(layout.leaves.offset, 157);
        assert_eq!(layout.tiles.offset, 187);
        assert_eq!(layout.tiles.length, 40);
    }

    #[test]
    fn rejects_foreign_files() {
        assert!(matches!(decode(&[0; LENGTH]), Err(Error::NotPmtiles)));
        assert!(matches!(decode(b"MBTiles"), Err(Error::NotPmtiles)));
        assert!(matches!(decode(b"PMTil"), Err(Error::NotPmtiles)));
        assert!(matches!(decode(b""), Err(Error::NotPmtiles)));
    }

    #[test]
    fn rejects_truncated_headers() {
        let bytes = encode(&header(), &Layout::contiguous(0, 0, 0, 0));
        assert!(matches!(
            decode(&bytes[..LENGTH - 1]),
            Err(Error::Malformed { .. })
        ));
    }

    #[test]
    fn rejects_other_versions() {
        let mut bytes = encode(&header(), &Layout::contiguous(0, 0, 0, 0));
        bytes[7] = 4;
        assert!(matches!(decode(&bytes), Err(Error::UnsupportedVersion(4))));
    }

    #[test]
    fn rejects_unknown_codecs() {
        let mut bytes = encode(&header(), &Layout::contiguous(0, 0, 0, 0));
        bytes[97] = 9;
        assert!(matches!(decode(&bytes), Err(Error::Malformed { .. })));
    }
}
