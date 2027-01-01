//! What can go wrong, in one place.

use std::io;

/// A failure of the archive.
///
/// An item the archive does not hold is not among them: it is `None`, a value the caller
/// shows as nothing. Neither is a dump line that does not read: it is counted in the
/// build's summary and skipped, since one malformed item in a hundred million is no reason
/// to throw away an hour's pass. What is left is reading, writing, and an archive that is
/// not one.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error(transparent)]
    Io(#[from] io::Error),

    /// The source does not begin with an archive's magic.
    #[error("not a wikidata archive")]
    NotAnArchive,

    /// The archive was written by a later version of the format.
    #[error("unsupported wikidata archive version {0}")]
    UnsupportedVersion(u32),

    /// The archive says something about itself that cannot be true.
    #[error("malformed wikidata archive: {detail}")]
    Malformed { detail: String },
}

/// The result of anything in this crate.
pub type Result<T> = std::result::Result<T, Error>;
