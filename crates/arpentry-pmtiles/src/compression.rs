//! The codecs an archive can apply to its directories, its metadata and its tiles.

use std::cell::RefCell;
use std::fmt;
use std::io::{self, Read, Write};

use flate2::Crc;
use flate2::write::DeflateEncoder;

use crate::{Error, Result};

/// A compression an archive declares for its directories and metadata, or for its tiles.
///
/// The discriminant is the value stored in the header, so the variants are in the order
/// the specification numbers them and a new one may only be appended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Compression {
    /// The archive does not say; a reader sniffs the bytes, and this crate refuses to.
    Unknown = 0,
    /// Stored as is.
    None = 1,
    /// Gzip, which is what nearly every archive uses.
    Gzip = 2,
    /// Brotli, behind the `brotli` feature.
    Brotli = 3,
    /// Zstandard, behind the `zstd` feature.
    Zstd = 4,
}

impl Compression {
    pub(crate) fn from_byte(value: u8) -> Option<Self> {
        Some(match value {
            0 => Compression::Unknown,
            1 => Compression::None,
            2 => Compression::Gzip,
            3 => Compression::Brotli,
            4 => Compression::Zstd,
            _ => return None,
        })
    }

    /// Decompresses bytes stored under this compression.
    ///
    /// # Errors
    ///
    /// [`Error::UnsupportedCompression`] for a codec this build cannot apply, and
    /// [`Error::Malformed`] when the bytes are not a valid stream of it.
    pub fn decompress(self, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let result = match self {
            Compression::None => return Ok(bytes.to_vec()),
            Compression::Gzip => flate2::read::GzDecoder::new(bytes).read_to_end(&mut out),
            #[cfg(feature = "brotli")]
            Compression::Brotli => {
                brotli::Decompressor::new(bytes, BROTLI_BUFFER).read_to_end(&mut out)
            }
            #[cfg(feature = "zstd")]
            Compression::Zstd => zstd::Decoder::new(bytes)?.read_to_end(&mut out),
            #[allow(unreachable_patterns, reason = "the arms above depend on features")]
            _ => return Err(Error::UnsupportedCompression(self)),
        };
        // The bytes are in memory, so the only failure is that they are not what the
        // archive says they are.
        result.map_err(|e| Error::malformed(format!("corrupt {self} stream: {e}")))?;
        Ok(out)
    }

    /// Compresses bytes for storage under this compression.
    ///
    /// # Errors
    ///
    /// [`Error::UnsupportedCompression`] for a codec this build cannot apply.
    pub fn compress(self, bytes: &[u8]) -> Result<Vec<u8>> {
        match self {
            Compression::None => Ok(bytes.to_vec()),
            Compression::Gzip => gzip(bytes),
            #[cfg(feature = "brotli")]
            Compression::Brotli => {
                let mut out = Vec::new();
                let params = brotli::enc::BrotliEncoderParams::default();
                brotli::BrotliCompress(&mut &*bytes, &mut out, &params)?;
                Ok(out)
            }
            #[cfg(feature = "zstd")]
            Compression::Zstd => Ok(zstd::encode_all(bytes, zstd::DEFAULT_COMPRESSION_LEVEL)?),
            #[allow(unreachable_patterns, reason = "the arms above depend on features")]
            _ => Err(Error::UnsupportedCompression(self)),
        }
    }
}

#[cfg(feature = "brotli")]
const BROTLI_BUFFER: usize = 4096;

thread_local! {
    /// The deflate encoder of this thread, kept from one call to the next.
    ///
    /// A deflate encoder owns several hundred kilobytes of hash tables, zeroed when it is
    /// made. Making one per tile, an archive's worth of tiles across every core, spends
    /// more time in the allocator -- and in the lock the allocator takes for a block that
    /// size -- than in compressing. Reset between streams, the tables are reused.
    static DEFLATE: RefCell<DeflateEncoder<Vec<u8>>> =
        RefCell::new(DeflateEncoder::new(Vec::new(), flate2::Compression::default()));
}

/// The bytes as a gzip member: the fixed header, the deflate stream, then the CRC-32 and
/// the length of the input, as RFC 1952 lays them out.
fn gzip(bytes: &[u8]) -> Result<Vec<u8>> {
    // Method 8 (deflate), no flags, no modification time, no extra flags, unknown OS.
    const HEADER: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    let deflated = DEFLATE.with(|encoder| -> io::Result<Vec<u8>> {
        let mut encoder = encoder.borrow_mut();
        encoder.write_all(bytes)?;
        // Finishes the stream into the vector it was writing, hands that vector out and
        // leaves the encoder reset over a fresh one.
        encoder.reset(Vec::new())
    })?;
    let mut crc = Crc::new();
    crc.update(bytes);
    let mut out = Vec::with_capacity(HEADER.len() + deflated.len() + 8);
    out.extend_from_slice(&HEADER);
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&crc.sum().to_le_bytes());
    out.extend_from_slice(&crc.amount().to_le_bytes());
    Ok(out)
}

impl fmt::Display for Compression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Compression::Unknown => "unknown",
            Compression::None => "none",
            Compression::Gzip => "gzip",
            Compression::Brotli => "brotli",
            Compression::Zstd => "zstd",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_gzip() {
        let bytes = b"the same bytes, the same bytes, the same bytes";
        let packed = Compression::Gzip.compress(bytes).unwrap();
        assert_eq!(&packed[..2], &[0x1f, 0x8b]);
        assert_eq!(Compression::Gzip.decompress(&packed).unwrap(), bytes);
    }

    /// The encoder a thread keeps must come back clean: a second stream is not a
    /// continuation of the first, and an empty one is a valid member too.
    #[test]
    fn each_gzip_stream_stands_alone() {
        let first = Compression::Gzip.compress(b"first").unwrap();
        let second = Compression::Gzip.compress(b"second, longer").unwrap();
        let empty = Compression::Gzip.compress(b"").unwrap();
        assert_eq!(
            Compression::Gzip.decompress(&second).unwrap(),
            b"second, longer"
        );
        assert_eq!(Compression::Gzip.decompress(&first).unwrap(), b"first");
        assert_eq!(Compression::Gzip.decompress(&empty).unwrap(), b"");
        assert_eq!(
            Compression::Gzip.compress(b"first").unwrap(),
            first,
            "the same input gives the same bytes, whatever went before"
        );
    }

    #[test]
    fn leaves_none_alone() {
        assert_eq!(Compression::None.compress(b"abc").unwrap(), b"abc");
        assert_eq!(Compression::None.decompress(b"abc").unwrap(), b"abc");
    }

    #[test]
    fn reports_corrupt_streams_as_malformed() {
        let error = Compression::Gzip.decompress(b"not gzip").unwrap_err();
        assert!(matches!(error, Error::Malformed { .. }), "{error}");
    }

    #[test]
    fn refuses_what_it_cannot_name() {
        let error = Compression::Unknown.decompress(b"").unwrap_err();
        assert!(matches!(
            error,
            Error::UnsupportedCompression(Compression::Unknown)
        ));
    }
}
