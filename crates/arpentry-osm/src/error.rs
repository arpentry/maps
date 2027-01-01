//! The failures a reader can report.

use std::io;

/// Anything that can go wrong while reading an OpenStreetMap file.
///
/// One type covers the three formats: a caller that reads whichever file it is handed
/// matches once, and the variants say enough to tell a truncated download from a file that
/// was never OpenStreetMap data.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file could not be read.
    #[error("i/o error")]
    Io(#[from] io::Error),

    /// A blob announced more bytes than it inflated to, which is what a truncated download
    /// looks like from inside. Reported here rather than as the protobuf error it would
    /// otherwise become further along.
    #[error("truncated blob: inflated {inflated} of the {announced} announced bytes")]
    TruncatedBlob {
        /// The number of bytes the blob header announced.
        announced: usize,
        /// The number of bytes that could be inflated.
        inflated: usize,
    },

    /// The blob is compressed with a codec this reader does not implement. Only raw and
    /// zlib blobs are produced in practice; the format reserves four more.
    #[error("unsupported blob compression: {0}")]
    UnsupportedCompression(&'static str),

    /// The XML could not be parsed.
    #[error("malformed xml")]
    Xml(#[from] quick_xml::Error),

    /// The file parsed but says something the format does not allow, such as a string index
    /// past the end of a block's string table, or a way member with no identifier.
    #[error("malformed {format} file: {detail}")]
    Malformed {
        /// The format being read.
        format: Format,
        /// What was wrong with it.
        detail: String,
    },
}

impl Error {
    pub(crate) fn malformed(format: Format, detail: impl Into<String>) -> Self {
        Error::Malformed {
            format,
            detail: detail.into(),
        }
    }
}

/// The format a [`Error::Malformed`] was reported against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// A `.osm.pbf` file.
    Pbf,
    /// A `.osm` or `.osc` file.
    Xml,
    /// A replication `state.txt` file.
    State,
}

impl std::fmt::Display for Format {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Format::Pbf => "pbf",
            Format::Xml => "xml",
            Format::State => "state",
        })
    }
}

/// The result of reading an OpenStreetMap file.
pub type Result<T> = std::result::Result<T, Error>;
