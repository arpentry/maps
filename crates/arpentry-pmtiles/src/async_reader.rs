//! Reading tiles and metadata out of an archive that is awaited.

use arpentry_io::AsyncReadAt;

use crate::archive::{Archive, INITIAL_READ, MAX_PIECE, Range, Step, Walk};
use crate::{Entry, Error, Header, Result, TileCoord, TileId};

/// An open archive, read by awaiting.
///
/// The [`Reader`](crate::Reader) for a source that is awaited rather than blocked on: an
/// archive on a bucket read through `arpentry_io::Http`, or a file behind
/// `arpentry_io::Blocking`. It opens with one read of the first 16 KB and answers a tile
/// in one more, or two when the tile's directory is not yet in hand, which against a
/// remote source is the whole of what there is to optimize.
///
/// ```no_run
/// use arpentry_io::Http;
/// use arpentry_pmtiles::{AsyncReader, TileCoord};
///
/// # async fn serve() -> arpentry_pmtiles::Result<()> {
/// let source = Http::new("https://example.com/planet.pmtiles")?;
/// let reader = AsyncReader::new(source).await?;
/// let coord = TileCoord::new(3, 4, 2).expect("within zoom 3");
/// if let Some(tile) = reader.tile(coord).await? {
///     println!("{} bytes, still {}", tile.len(), reader.header().tile_compression);
/// }
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct AsyncReader<S> {
    source: S,
    archive: Archive,
}

impl<S: AsyncReadAt> AsyncReader<S> {
    /// Opens an archive over the bytes of one, reading its header and root directory.
    ///
    /// # Errors
    ///
    /// As [`Reader::new`](crate::Reader::new).
    pub async fn new(source: S) -> Result<Self> {
        let mut head = vec![0; INITIAL_READ];
        let available = read_available(&source, &mut head).await?;
        head.truncate(available);
        let opening = Archive::open(&head)?;
        let archive = if let Some(root) = opening.root {
            Archive::new(opening.header, opening.layout, root)?
        } else {
            let root = read(&source, opening.root_range).await?;
            Archive::new(opening.header, opening.layout, &root)?
        };
        Ok(AsyncReader { source, archive })
    }

    /// What the archive says about its tileset.
    #[must_use]
    pub fn header(&self) -> &Header {
        self.archive.header()
    }

    /// The JSON metadata, decompressed, as [`Reader::metadata`](crate::Reader::metadata).
    ///
    /// # Errors
    ///
    /// Fails if the section cannot be read, decompressed, or is not UTF-8.
    pub async fn metadata(&self) -> Result<String> {
        let bytes = self.read(self.archive.metadata()?).await?;
        let json = self.header().internal_compression.decompress(&bytes)?;
        String::from_utf8(json).map_err(|_| Error::malformed("metadata is not UTF-8"))
    }

    /// A tile as stored, or `None` when the archive does not address it, as
    /// [`Reader::tile`](crate::Reader::tile).
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read or the archive's directories are malformed.
    pub async fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>> {
        let tile_id = TileId::from(coord);
        let mut at = Walk::default();
        loop {
            match self.archive.walk(tile_id, &mut at)? {
                Step::Found(None) => return Ok(None),
                Step::Found(Some(entry)) => return self.tile_data(&entry).await.map(Some),
                Step::Fetch(pointer) => {
                    let bytes = self.read(self.archive.leaf(&pointer)?).await?;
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
    pub async fn tile_data(&self, entry: &Entry) -> Result<Vec<u8>> {
        self.read(self.archive.tile_data(entry)?).await
    }

    async fn read(&self, range: Range) -> Result<Vec<u8>> {
        read(&self.source, range).await
    }
}

async fn read<S: AsyncReadAt>(source: &S, range: Range) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while bytes.len() < range.length {
        let filled = bytes.len();
        bytes.resize(range.length.min(filled + MAX_PIECE), 0);
        let offset = range.offset + filled as u64;
        source.read_exact_at(&mut bytes[filled..], offset).await?;
    }
    Ok(bytes)
}

/// Fills as much of the buffer as the source has from its start, and says how much.
async fn read_available<S: AsyncReadAt>(source: &S, buffer: &mut [u8]) -> Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        let n = source.read_at(&mut buffer[filled..], filled as u64).await?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    Ok(filled)
}
