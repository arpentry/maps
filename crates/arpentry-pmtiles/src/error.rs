//! The failures reading or writing an archive can report.

use std::io;

use crate::{Compression, TileCoord};

/// Anything that can go wrong with a PMTiles archive.
///
/// The variants tell a source that could not be read from a file that was never an
/// archive, and both from an archive that a reader cannot make sense of; a caller that
/// only wants to know whether a tile came back matches once, on the whole type.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The source could not be read, or the archive could not be written.
    #[error("i/o error")]
    Io(#[from] io::Error),

    /// The file does not start with the `PMTiles` magic bytes.
    #[error("not a PMTiles archive")]
    NotPmtiles,

    /// The archive follows a version of the specification other than 3.
    #[error("unsupported PMTiles specification version {0}")]
    UnsupportedVersion(u8),

    /// The archive uses a compression this build cannot apply: brotli and zstd are
    /// features, and the specification's `unknown` names no codec at all.
    #[error("unsupported compression: {0}")]
    UnsupportedCompression(Compression),

    /// The archive parsed but says something the format does not allow: a directory whose
    /// varints run past its end, an entry pointing outside its section, a codec value the
    /// specification does not define.
    #[error("malformed archive: {detail}")]
    Malformed {
        /// What was wrong with it.
        detail: String,
    },

    /// The same tile was added to a writer twice.
    #[error("tile {0} was added twice")]
    DuplicateTile(TileCoord),
}

impl Error {
    pub(crate) fn malformed(detail: impl Into<String>) -> Self {
        Error::Malformed {
            detail: detail.into(),
        }
    }
}

/// The result of reading or writing an archive.
pub type Result<T> = std::result::Result<T, Error>;
