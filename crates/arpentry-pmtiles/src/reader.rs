//! Reading tiles and metadata out of an archive that blocks.
//!
//! Ported from `PMTilesReader.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;

use arpentry_io::ReadAt;

use crate::archive::{Archive, INITIAL_READ, MAX_PIECE, Range, Step, Walk};
use crate::directory::Directory;
use crate::{Entry, Error, Header, Result, TileCoord, TileId};

/// An open archive, read by blocking.
///
/// Stated over a [`ReadAt`] rather than a file, so that a file, a memory map or a byte
/// slice in a test all read the same way; an archive on a server is read by an
/// [`AsyncReader`](crate::AsyncReader). Every method takes `&self`: one reader answers
/// as many tiles at once as a server asks it for.
///
/// ```no_run
/// use arpentry_pmtiles::{Reader, TileCoord};
///
/// # fn main() -> arpentry_pmtiles::Result<()> {
/// let reader = Reader::open("planet.pmtiles")?;
/// let coord = TileCoord::new(3, 4, 2).expect("within zoom 3");
/// if let Some(tile) = reader.tile(coord)? {
///     // Still compressed as the header declares: a server forwards it as is.
///     let raw = reader.header().tile_compression.decompress(&tile)?;
///     println!("{} bytes", raw.len());
/// }
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Reader<S = File> {
    source: S,
    archive: Archive,
}

impl Reader<File> {
    /// Opens an archive on this machine.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened, or as [`Reader::new`] does.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Reader::new(File::open(path)?)
    }
}

impl<S: ReadAt> Reader<S> {
    /// Opens an archive over the bytes of one, reading its header and root directory.
    ///
    /// # Errors
    ///
    /// [`Error::NotPmtiles`] if the source does not start with an archive,
    /// [`Error::UnsupportedVersion`] if it is not a version 3 archive,
    /// [`Error::UnsupportedCompression`] if its directories use a codec this build
    /// lacks, [`Error::Malformed`] if its header or root directory cannot be read, and
    /// [`Error::Io`] if the source cannot be.
    pub fn new(source: S) -> Result<Self> {
        let mut head = vec![0; INITIAL_READ];
        let available = read_available(&source, &mut head)?;
        head.truncate(available);
        let opening = Archive::open(&head)?;
        let archive = if let Some(root) = opening.root {
            Archive::new(opening.header, opening.layout, root)?
        } else {
            let root = read(&source, opening.root_range)?;
            Archive::new(opening.header, opening.layout, &root)?
        };
        Ok(Reader { source, archive })
    }

    /// What the archive says about its tileset.
    #[must_use]
    pub fn header(&self) -> &Header {
        self.archive.header()
    }

    /// The JSON metadata, decompressed.
    ///
    /// Returned as text rather than parsed: what is in it is between the producer and
    /// the consumer of the tileset, and a server forwards it whole.
    ///
    /// # Errors
    ///
    /// Fails if the section cannot be read, decompressed, or is not UTF-8.
    pub fn metadata(&self) -> Result<String> {
        let bytes = self.read(self.archive.metadata()?)?;
        let json = self.header().internal_compression.decompress(&bytes)?;
        String::from_utf8(json).map_err(|_| Error::malformed("metadata is not UTF-8"))
    }

    /// A tile, or `None` when the archive does not address it.
    ///
    /// The bytes are returned exactly as stored, still compressed with
    /// [`Header::tile_compression`]: a server forwards them unchanged, and decompressing
    /// here would only force it to compress again.
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read or the archive's directories are malformed.
    pub fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>> {
        let tile_id = TileId::from(coord);
        let mut at = Walk::default();
        loop {
            match self.archive.walk(tile_id, &mut at)? {
                Step::Found(None) => return Ok(None),
                Step::Found(Some(entry)) => return self.tile_data(&entry).map(Some),
                Step::Fetch(pointer) => {
                    let bytes = self.read(self.archive.leaf(&pointer)?)?;
                    self.archive.enter(&mut at, &pointer, &bytes)?;
                }
            }
        }
    }

    /// The bytes a tile entry addresses, as stored.
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read, or the entry points outside the tile data.
    pub fn tile_data(&self, entry: &Entry) -> Result<Vec<u8>> {
        self.read(self.archive.tile_data(entry)?)
    }

    /// Every tile entry of the archive, in tile id order.
    ///
    /// Together with [`tile_data`](Self::tile_data) this is what a tool that copies,
    /// converts or checks an archive is built from: each blob is visited once however
    /// many tiles share it.
    pub fn entries(&self) -> Entries<'_, S> {
        Entries {
            reader: self,
            stack: vec![(Arc::clone(self.archive.root()), 0)],
        }
    }

    /// The leaf a pointer names, from the cache or from the source.
    fn leaf(&self, pointer: &Entry) -> Result<Arc<Directory>> {
        if let Some(leaf) = self.archive.cached_leaf(pointer.offset()) {
            return Ok(leaf);
        }
        let bytes = self.read(self.archive.leaf(pointer)?)?;
        self.archive.decode_leaf(pointer, &bytes)
    }

    fn read(&self, range: Range) -> Result<Vec<u8>> {
        read(&self.source, range)
    }
}

fn read<S: ReadAt>(source: &S, range: Range) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while bytes.len() < range.length {
        let filled = bytes.len();
        bytes.resize(range.length.min(filled + MAX_PIECE), 0);
        let offset = range.offset + filled as u64;
        source.read_exact_at(&mut bytes[filled..], offset)?;
    }
    Ok(bytes)
}

/// Fills as much of the buffer as the source has from its start, and says how much.
fn read_available<S: ReadAt>(source: &S, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let n = source.read_at(&mut buffer[filled..], filled as u64)?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}

/// The tile entries of an archive in tile id order, from [`Reader::entries`].
#[derive(Debug)]
pub struct Entries<'a, S> {
    reader: &'a Reader<S>,
    /// The directories being walked, innermost last, each with the index of its next
    /// entry.
    stack: Vec<(Arc<Directory>, usize)>,
}

impl<S: ReadAt> Iterator for Entries<'_, S> {
    type Item = Result<Entry>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let depth = self.stack.len();
            let (directory, index) = self.stack.last_mut()?;
            let Some(entry) = directory.entries().get(*index) else {
                self.stack.pop();
                continue;
            };
            *index += 1;
            if !entry.is_leaf() {
                return Some(Ok(*entry));
            }
            if depth > crate::archive::MAX_DIRECTORY_DEPTH {
                return Some(Err(Error::malformed("leaf directories nested too deep")));
            }
            match self.reader.leaf(entry) {
                Ok(leaf) => self.stack.push((leaf, 0)),
                Err(e) => return Some(Err(e)),
            }
        }
    }
}
