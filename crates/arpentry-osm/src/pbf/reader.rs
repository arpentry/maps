//! Reading a PBF file that can be read at an offset.

use std::fs::File;
use std::path::Path;

use super::blob::{self, Decoder, FRAME_WINDOW, Span};
use super::{Block, Entities, HeaderBlock};
use crate::error::{Error, Format, Result};
use arpentry_io::ReadAt;

/// Reads the blocks of a PBF file.
///
/// Opening one walks the file's blob headers, skipping over the payloads, which leaves a
/// table of where every block starts. Nothing about that table reaches a caller: blocks are
/// asked for by index, and the reader does the positioned read, the decompression and the
/// protobuf parse.
///
/// The scan is the only sequential part of reading a file. Past it, every block is
/// independent, so [`block`](Self::block) takes `&self` and any number of threads may decode
/// different blocks of one file at once.
///
/// ```no_run
/// # fn main() -> Result<(), arpentry_osm::Error> {
/// let reader = arpentry_osm::pbf::Reader::open("monaco.osm.pbf")?;
/// println!("{:?}", reader.header()?.header.writing_program);
/// for block in reader.blocks() {
///     for node in block?.data().into_iter().flat_map(|data| data.nodes()) {
///         println!("{}", node.id());
///     }
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct Reader<S = File> {
    source: S,
    spans: Vec<Span>,
}

impl Reader<File> {
    /// Opens a PBF file.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened or is not a PBF file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Reader::new(File::open(path)?)
    }
}

impl<S: ReadAt> Reader<S> {
    /// Reads a PBF file from any source that can be read at an offset.
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read or is not a PBF file.
    pub fn new(source: S) -> Result<Self> {
        let spans = scan(&source)?;
        Ok(Reader { source, spans })
    }

    /// The number of blocks in the file, including its header block.
    #[must_use]
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// Whether the file holds no blocks at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }

    /// Reads and decodes one block.
    ///
    /// Allocates the buffers it decodes through, so a loop over many blocks should use
    /// [`blocks`](Self::blocks), or a [`Decoder`] of its own, both of which keep them.
    ///
    /// # Errors
    ///
    /// Fails if the index is out of range, or if the block cannot be read or decoded.
    pub fn block(&self, index: usize) -> Result<Block> {
        Decoder::new().read(&self.source, self.span(index)?)
    }

    /// The block that describes the file: where it came from, and the area it covers.
    ///
    /// # Errors
    ///
    /// Fails if the file is empty or does not begin with a header block.
    pub fn header(&self) -> Result<HeaderBlock> {
        blob::header_block(self.block(0)?)
    }

    /// The blocks of the file, in order, decoded on the calling thread.
    ///
    /// The iterator keeps one set of buffers for the whole run.
    pub fn blocks(&self) -> Blocks<'_, S> {
        Blocks {
            reader: self,
            decoder: Decoder::new(),
            index: 0,
        }
    }

    /// The entities of the file, in order, copied into the owned model.
    ///
    /// The convenience: it allocates per entity, where walking the views on a
    /// [`DataBlock`](super::DataBlock) does not.
    pub fn entities(&self) -> Entities<Blocks<'_, S>> {
        Entities::new(self.blocks())
    }

    pub(super) fn source(&self) -> &S {
        &self.source
    }

    pub(super) fn span(&self, index: usize) -> Result<Span> {
        self.spans
            .get(index)
            .copied()
            .ok_or_else(|| Error::malformed(Format::Pbf, format!("no block at index {index}")))
    }
}

/// Walks the blob headers of a file, seeking over the payloads.
///
/// One positioned read per blob, into a buffer on the stack: a header is a few dozen bytes
/// against a payload of tens of kilobytes, so a file is indexed for about a thousandth of
/// the I/O reading it would cost.
fn scan<S: ReadAt>(source: &S) -> Result<Vec<Span>> {
    let end = source.len()?;
    let mut spans = Vec::new();
    let mut offset = 0u64;
    let mut window = [0u8; FRAME_WINDOW];

    while offset < end {
        let wanted = FRAME_WINDOW.min(usize::try_from(end - offset).unwrap_or(FRAME_WINDOW));
        if wanted < 4 {
            return Err(blob::ends_inside_a_header());
        }
        source.read_exact_at(&mut window[..wanted], offset)?;
        let header_length = blob::header_length([window[0], window[1], window[2], window[3]])?;

        // A header longer than the window is not something a writer produces, but reading it
        // rather than rejecting it keeps the reader's acceptance the same as the stream's.
        let frame = if 4 + header_length <= wanted {
            blob::frame(&window[4..4 + header_length])?
        } else {
            let mut header = vec![0u8; header_length];
            source.read_exact_at(&mut header, offset + 4)?;
            blob::frame(&header)?
        };

        offset += frame.length as u64;
        spans.push(Span {
            offset,
            length: frame.payload_length,
            kind: frame.kind,
        });
        offset += frame.payload_length as u64;
    }
    Ok(spans)
}

/// An iterator over the blocks of a [`Reader`].
///
/// Created by [`Reader::blocks`].
#[derive(Debug)]
pub struct Blocks<'a, S> {
    reader: &'a Reader<S>,
    decoder: Decoder,
    index: usize,
}

impl<S: ReadAt> Iterator for Blocks<'_, S> {
    type Item = Result<Block>;

    fn next(&mut self) -> Option<Self::Item> {
        let span = *self.reader.spans.get(self.index)?;
        self.index += 1;
        Some(self.decoder.read(self.reader.source(), span))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.reader.spans.len() - self.index;
        (remaining, Some(remaining))
    }
}

impl<S: ReadAt> ExactSizeIterator for Blocks<'_, S> {}

#[cfg(feature = "rayon")]
impl<S: ReadAt> Reader<S> {
    /// The blocks of the file, decoded across a thread pool.
    ///
    /// Blocks come back in whatever order the workers finish them. Order matters only if the
    /// blocks feed a [`GeometryBuilder`](crate::geometry::GeometryBuilder), and building
    /// geometry at this scale wants two passes -- one filling the store, one reading it --
    /// neither of which needs one.
    ///
    /// This is a convenience, not the mechanism: [`block`](Self::block) takes `&self`, so a
    /// caller with its own pool, its own backpressure or its own ordering can drive the
    /// reader directly and lose nothing.
    pub fn par_blocks(&self) -> impl rayon::iter::ParallelIterator<Item = Result<Block>> + '_ {
        use rayon::iter::{IntoParallelRefIterator, ParallelIterator};

        self.spans
            .par_iter()
            .map_init(Decoder::new, |decoder, span| {
                decoder.read(self.source(), *span)
            })
    }
}

/// Reads a PBF file that cannot be seeked, such as a pipe or an HTTP body.
///
/// Every payload byte passes through the calling thread, and nothing can be revisited, so
/// this is the slower way to read a file. Prefer [`Reader`] whenever the source can be read
/// at an offset -- which includes any file on disk.
///
/// ```no_run
/// # fn main() -> Result<(), arpentry_osm::Error> {
/// let stdin = std::io::stdin().lock();
/// for block in arpentry_osm::pbf::stream(stdin) {
///     println!("{:?}", block?.data().map(|data| data.nodes().count()));
/// }
/// # Ok(()) }
/// ```
pub fn stream<R: std::io::Read>(reader: R) -> Stream<R> {
    Stream {
        reader,
        decoder: Decoder::new(),
        scratch: Vec::new(),
        done: false,
    }
}

/// An iterator over the blocks of a stream.
///
/// Created by [`stream`].
#[derive(Debug)]
pub struct Stream<R> {
    reader: R,
    decoder: Decoder,
    scratch: Vec<u8>,
    done: bool,
}

impl<R: std::io::Read> Stream<R> {
    fn read(&mut self) -> Result<Option<Block>> {
        let Some(frame) = blob::read_frame(&mut self.reader, &mut self.scratch)? else {
            return Ok(None);
        };
        self.decoder
            .decode(frame.kind, frame.payload_length, |payload| {
                self.reader.read_exact(payload)
            })
            .map(Some)
    }
}

impl<R: std::io::Read> Iterator for Stream<R> {
    type Item = Result<Block>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.read() {
            Ok(Some(block)) => Some(Ok(block)),
            Ok(None) => {
                self.done = true;
                None
            }
            // A file that cannot be framed cannot be resynchronised, so the error ends the
            // iteration rather than repeating at every remaining byte.
            Err(e) => {
                self.done = true;
                Some(Err(e))
            }
        }
    }
}
