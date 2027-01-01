//! The framing of a PBF file, and the decoding of one blob.
//!
//! A file is a sequence of blobs: a big-endian length, a `BlobHeader` saying what kind of
//! block follows and how long its payload is, then the payload. The payload is a `Blob`
//! message wrapping the compressed bytes of the block itself.

use std::io::{self, Read};

use flate2::{Decompress, FlushDecompress};

use super::wire::{Cursor, Field, Wire, as_i32, fields};
use super::{Block, DataBlock, HeaderBlock, block};
use crate::error::{Error, Format, Result};

/// Which of the two block types a blob carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Header,
    Data,
}

impl Kind {
    fn parse(kind: &str) -> Result<Self> {
        match kind {
            "OSMHeader" => Ok(Kind::Header),
            "OSMData" => Ok(Kind::Data),
            other => Err(Error::malformed(
                Format::Pbf,
                format!("unknown blob type: {other}"),
            )),
        }
    }
}

/// Where one blob sits, and what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) offset: u64,
    pub(super) length: usize,
    pub(super) kind: Kind,
}

/// The framing that precedes a payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Frame {
    pub(super) kind: Kind,
    /// How many bytes the framing took, length prefix included.
    pub(super) length: usize,
    /// How many bytes of payload follow it.
    pub(super) payload_length: usize,
}

/// The most framing a well-formed file writes: four bytes of length and a header naming a
/// type of at most a dozen characters. A scan reads this much in one go and almost always
/// finds the whole header inside it.
pub(super) const FRAME_WINDOW: usize = 64;

/// The most bytes the format allows a blob header, and a blob, compressed or not. A length
/// is what the file claims, so it is held to these before anything is allocated by it.
const MAX_HEADER_LENGTH: usize = 64 << 10;
const MAX_BLOB_LENGTH: usize = 32 << 20;

/// How long the blob header is that a length prefix announces.
///
/// With [`frame`], the one place the framing is interpreted, so that the indexed scan and the
/// streaming reader cannot come to disagree about which files they accept.
pub(super) fn header_length(prefix: [u8; 4]) -> Result<usize> {
    bounded(u32::from_be_bytes(prefix), MAX_HEADER_LENGTH, "blob header")
}

/// Decodes a blob header, given whole and without the length before it.
pub(super) fn frame(header: &[u8]) -> Result<Frame> {
    let length = 4 + header.len();
    let (mut kind, mut payload_length) = (None, None);
    for field in fields(header) {
        // The type of block that follows, and the bytes of its blob.
        match field.ok_or_else(|| Error::malformed(Format::Pbf, "a malformed blob header"))? {
            (1, Field::Bytes(name)) => kind = Some(Kind::parse(&String::from_utf8_lossy(name))?),
            (3, Field::Varint(size)) => payload_length = Some(as_i32(size)),
            _ => {}
        }
    }
    let (Some(kind), Some(payload_length)) = (kind, payload_length) else {
        return Err(Error::malformed(
            Format::Pbf,
            "a blob header without a type or a size",
        ));
    };
    Ok(Frame {
        kind,
        length,
        payload_length: bounded(payload_length, MAX_BLOB_LENGTH, "blob")?,
    })
}

/// A length the file claims, if it is one the format allows.
fn bounded<T>(length: T, most: usize, what: &str) -> Result<usize>
where
    T: Copy + std::fmt::Display + TryInto<usize>,
{
    length
        .try_into()
        .ok()
        .filter(|length| *length <= most)
        .ok_or_else(|| {
            Error::malformed(
                Format::Pbf,
                format!("a {what} of {length} bytes, where the format allows {most}"),
            )
        })
}

/// Reads the framing of the next blob from a stream, or `None` at the end of the file.
///
/// Only an end of file that falls exactly between two blobs is a normal termination; a blob
/// that stops halfway is an error.
pub(super) fn read_frame<R: Read>(reader: &mut R, scratch: &mut Vec<u8>) -> Result<Option<Frame>> {
    scratch.clear();
    reader.by_ref().take(4).read_to_end(scratch)?;
    if scratch.is_empty() {
        return Ok(None);
    }
    let Ok(prefix) = <[u8; 4]>::try_from(scratch.as_slice()) else {
        return Err(ends_inside_a_header());
    };
    scratch.clear();
    scratch.resize(header_length(prefix)?, 0);
    reader.read_exact(scratch)?;
    frame(scratch).map(Some)
}

/// What a file reports that stops between the start of a blob and its payload.
pub(super) fn ends_inside_a_header() -> Error {
    Error::malformed(Format::Pbf, "file ends inside a blob header")
}

/// How the bytes of a block are compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Compression {
    None,
    Zlib,
    /// A codec the format reserves and no writer in practice emits.
    Unsupported(&'static str),
}

/// The contents of a `Blob` message, borrowed from the payload it was read out of.
#[derive(Debug, Clone, Copy)]
struct Wrapper<'a> {
    compression: Compression,
    data: &'a [u8],
    /// The size the block inflates to, which the blob announces.
    raw_size: usize,
}

/// Reads the `Blob` wrapper without copying the bytes it wraps.
///
/// Two fields are wanted out of a message whose payload is the whole compressed block, so
/// this walks the wire format rather than decoding it: a generated decoder would allocate a
/// buffer and copy every compressed byte into it, which over a planet is 80 GB of memory
/// bandwidth spent to look at a length and a tag.
fn wrapper(payload: &[u8]) -> Result<Wrapper<'_>> {
    let malformed = || Error::malformed(Format::Pbf, "malformed blob wrapper");
    let mut compression = None;
    let mut data: &[u8] = &[];
    let mut raw_size = 0usize;
    let mut cursor = Cursor::new(payload);

    while !cursor.is_empty() {
        let (field, wire) = cursor.tag().ok_or_else(malformed)?;
        match (field, wire) {
            // raw_size, the uncompressed length.
            (2, Wire::Varint) => {
                raw_size = usize::try_from(cursor.varint().ok_or_else(malformed)?)
                    .map_err(|_| malformed())?;
            }
            // The data itself, whose field number names the codec.
            (1 | 3..=7, Wire::Bytes) => {
                data = cursor.bytes().ok_or_else(malformed)?;
                compression = Some(match field {
                    1 => Compression::None,
                    3 => Compression::Zlib,
                    4 => Compression::Unsupported("lzma"),
                    5 => Compression::Unsupported("bzip2"),
                    6 => Compression::Unsupported("lz4"),
                    _ => Compression::Unsupported("zstd"),
                });
            }
            // A field this reader does not know. Skipping by wire type is what lets an older
            // reader read a file written against a newer schema.
            _ => cursor.skip(wire).ok_or_else(malformed)?,
        }
    }

    match compression {
        Some(compression) => Ok(Wrapper {
            compression,
            data,
            raw_size,
        }),
        None => Err(Error::malformed(Format::Pbf, "blob carries no data")),
    }
}

/// Decodes blobs, keeping the buffers and the decompressor between them.
///
/// A block inflates to around a megabyte, so decoding a planet through a fresh buffer each
/// time allocates and zero-fills tens of gigabytes for nothing. One of these per thread
/// spends that once.
///
/// [`Reader::blocks`](super::Reader::blocks) and
/// [`Reader::par_blocks`](super::Reader::par_blocks) carry one already. Reach for this only
/// when driving a pool of your own:
///
/// ```no_run
/// # fn main() -> Result<(), arpentry_osm::Error> {
/// # use arpentry_osm::pbf::{Decoder, Reader};
/// let reader = Reader::open("monaco.osm.pbf")?;
/// let mut decoder = Decoder::new();
/// for index in 0..reader.len() {
///     let block = decoder.block(&reader, index)?;
/// }
/// # Ok(()) }
/// ```
pub struct Decoder {
    payload: Vec<u8>,
    zlib: Decompress,
}

impl std::fmt::Debug for Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Decoder").finish_non_exhaustive()
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    /// Creates a decoder.
    #[must_use]
    pub fn new() -> Self {
        Decoder {
            payload: Vec::new(),
            zlib: Decompress::new(true),
        }
    }

    /// Reads and decodes the block at an index of a reader.
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read, or if the blob is not a well-formed block.
    pub fn block<S: super::ReadAt>(
        &mut self,
        reader: &super::Reader<S>,
        index: usize,
    ) -> Result<Block> {
        let span = reader.span(index)?;
        self.read(reader.source(), span)
    }

    pub(super) fn read<S: super::ReadAt>(&mut self, source: &S, span: Span) -> Result<Block> {
        self.decode(span.kind, span.length, |payload| {
            source.read_exact_at(payload, span.offset)
        })
    }

    /// Decodes a blob of a kind and a length whose payload `fill` reads, from wherever it is.
    pub(super) fn decode(
        &mut self,
        kind: Kind,
        length: usize,
        fill: impl FnOnce(&mut [u8]) -> io::Result<()>,
    ) -> Result<Block> {
        self.payload.clear();
        self.payload.resize(length, 0);
        fill(&mut self.payload)?;
        let wrapper = wrapper(&self.payload)?;
        // The block keeps these bytes -- its views borrow from them -- so they are inflated
        // into a buffer of their own rather than copied out of a shared one afterwards.
        let bytes = match wrapper.compression {
            Compression::None => wrapper.data.to_vec(),
            Compression::Zlib => inflate(&mut self.zlib, wrapper.data, wrapper.raw_size)?,
            Compression::Unsupported(codec) => {
                return Err(Error::UnsupportedCompression(codec));
            }
        };
        match kind {
            Kind::Header => block::header(&bytes).map(Block::Header),
            Kind::Data => DataBlock::new(bytes).map(Block::Data),
        }
    }
}

/// Inflates into a buffer, checking the size the blob announced.
///
/// A truncated blob inflates to fewer bytes than announced without raising anything, and the
/// partially filled buffer would then fail to parse as protobuf, far from the actual cause.
fn inflate(zlib: &mut Decompress, data: &[u8], announced: usize) -> Result<Vec<u8>> {
    let announced = bounded(announced, MAX_BLOB_LENGTH, "block")?;
    // `with_capacity` leaves the memory untouched, where a zero-filled buffer would be
    // written twice: once with zeroes and once with the block.
    let mut bytes = Vec::with_capacity(announced);
    zlib.reset(true);
    zlib.decompress_vec(data, &mut bytes, FlushDecompress::Finish)
        .map_err(|e| Error::malformed(Format::Pbf, format!("corrupt blob: {e}")))?;
    if bytes.len() != announced {
        return Err(Error::TruncatedBlob {
            announced,
            inflated: bytes.len(),
        });
    }
    Ok(bytes)
}

/// The header block of a file, when a caller asks for it on its own.
pub(super) fn header_block(block: Block) -> Result<HeaderBlock> {
    match block {
        Block::Header(header) => Ok(header),
        Block::Data(_) => Err(Error::malformed(
            Format::Pbf,
            "the first block of the file is not a header",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wrapper parse is hand-rolled, so it is held to what a generated decoder produces.
    #[test]
    fn reads_an_uncompressed_wrapper() {
        // field 1 (raw), length 3, "abc"; then field 2 (raw_size) = 3.
        let payload = [0x0a, 0x03, b'a', b'b', b'c', 0x10, 0x03];
        let wrapper = wrapper(&payload).expect("a well-formed wrapper");
        assert_eq!(wrapper.compression, Compression::None);
        assert_eq!(wrapper.data, b"abc");
        assert_eq!(wrapper.raw_size, 3);
    }

    #[test]
    fn skips_a_field_it_does_not_know() {
        // field 9, varint 1 -- unknown -- then field 3 (zlib), length 1.
        let payload = [0x48, 0x01, 0x1a, 0x01, 0xff];
        let wrapper = wrapper(&payload).expect("an unknown field is skipped");
        assert_eq!(wrapper.compression, Compression::Zlib);
        assert_eq!(wrapper.data, [0xff]);
    }

    #[test]
    fn reads_a_blob_header() {
        // field 1 (type), "OSMData"; field 2 (index data), a byte; field 3 (datasize), 300.
        let header = b"\x0a\x07OSMData\x12\x01\xff\x18\xac\x02";
        let read = frame(header).unwrap();
        assert_eq!(read.kind, Kind::Data);
        assert_eq!((read.length, read.payload_length), (4 + header.len(), 300));
    }

    #[test]
    fn refuses_a_blob_header_that_says_too_little_or_too_much() {
        for (header, what) in [
            (&b"\x0a\x07OSMData"[..], "no size"),
            (b"\x18\x05", "no type"),
            (b"\x0a\x07OSM", "cut short"),
            (b"\x0a\x04Tile\x18\x05", "another type"),
            // A size of -1, as the format writes one.
            (
                b"\x0a\x07OSMData\x18\xff\xff\xff\xff\xff\xff\xff\xff\xff\x01",
                "a negative size",
            ),
        ] {
            assert!(frame(header).is_err(), "{what}");
        }
    }

    #[test]
    fn reports_a_wrapper_with_no_data() {
        assert!(wrapper(&[0x10, 0x03]).is_err());
    }
}
