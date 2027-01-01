//! What can go wrong, in one place.

use std::io;

/// A failure of the gazetteer.
///
/// A query is not among them. Asking for a name that is not there, or for a viewport no
/// tier covers, is an empty answer and not a failure: the caller has nothing to decide
/// about it, so it is a value. What is left is reading, writing, and an archive that is
/// not one.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),

    /// The source does not begin with an archive's magic.
    #[error("not a gazetteer archive")]
    NotAnArchive,

    /// The archive was written by a later version of the format.
    #[error("unsupported gazetteer version {0}")]
    UnsupportedVersion(u32),

    /// The archive says something about itself that cannot be true.
    #[error("malformed gazetteer: {detail}")]
    Malformed { detail: String },
}

/// The transducer's failures are the archive's: a shard whose transducer will not open is
/// a malformed shard, which is what the caller can act on.
impl From<fst::Error> for Error {
    fn from(error: fst::Error) -> Self {
        match error {
            fst::Error::Io(error) => Self::Io(error),
            other @ fst::Error::Fst(_) => Self::Malformed {
                detail: other.to_string(),
            },
        }
    }
}

/// The result of anything in this crate.
pub type Result<T> = std::result::Result<T, Error>;
