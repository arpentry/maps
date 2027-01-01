//! Reading and writing PMTiles archives.
//!
//! A [PMTiles](https://github.com/protomaps/PMTiles) archive is a tileset in one file,
//! laid out so that a reader with nothing but range requests -- a browser against a
//! bucket, a server against a disk -- can open it and fetch any tile in a few reads: a
//! header says where the directories are, a directory says where a tile is, and each of
//! those is a read of a known length at a known offset.
//!
//! - [`Reader`] opens an archive over any [`ReadAt`] and answers tiles by coordinate,
//!   from as many threads as ask; [`AsyncReader`] does the same over an
//!   [`AsyncReadAt`], which is how an archive on a server is read.
//! - [`Writer`] takes tiles in any order and assembles an archive, storing repeated
//!   contents once and deriving the header from what it was given.
//! - [`TileCoord`] and [`TileId`] are the two names a tile has -- its zoom, column and
//!   row, and its position in the archive's order -- and convert both ways.
//!
//! Tiles pass through both ends as stored: the archive declares their
//! [`Compression`], and [`Compression::compress`] and [`Compression::decompress`] are
//! there for whoever needs to change it, so that a server forwarding tiles pays for
//! neither.
//!
//! ```
//! use arpentry_pmtiles::{Compression, Reader, TileCoord, Writer};
//!
//! # fn main() -> arpentry_pmtiles::Result<()> {
//! # let directory = tempfile::tempdir()?;
//! # let path = directory.path().join("hello.pmtiles");
//! let mut writer = Writer::create(&path)?;
//! writer.set_tile_compression(Compression::None);
//! writer.set_metadata(r#"{"name":"hello"}"#);
//! let coord = TileCoord::new(0, 0, 0).expect("the one tile of zoom 0");
//! writer.add_tile(coord, b"a tile")?;
//! writer.finish()?;
//!
//! let reader = Reader::open(&path)?;
//! assert_eq!(reader.tile(coord)?.as_deref(), Some(&b"a tile"[..]));
//! assert_eq!(reader.metadata()?, r#"{"name":"hello"}"#);
//! # Ok(()) }
//! ```

// PMTiles and Web Mercator are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod archive;
mod async_reader;
mod compression;
mod directory;
mod error;
mod header;
mod reader;
mod tile;
mod writer;

pub use arpentry_io::{AsyncReadAt, ReadAt};

pub use async_reader::AsyncReader;
pub use compression::Compression;
pub use directory::Entry;
pub use error::{Error, Result};
pub use header::{Bounds, Center, Header, TileType};
pub use reader::{Entries, Reader};
pub use tile::{MAX_ZOOM, TileCoord, TileId};
pub use writer::Writer;
