//! What can go wrong opening or writing a collection.

use std::io;
use std::path::PathBuf;

/// Everything that can go wrong with a collection, in one type a caller matches once.
///
/// Reading a collection once it is open cannot fail, so every variant here is met either
/// at [`Collection::open`](crate::Collection::open) or while a collection is written.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CollectionError {
    /// The name is not one a collection can have: lowercase letters, digits, `_` and `.`,
    /// not starting with a `.`, which is reserved for what a writer is building.
    #[error("'{0}' is not a collection name: use lowercase letters, digits, '_' and '.'")]
    InvalidName(String),

    /// There is no collection at the path.
    #[error("there is no collection at {}", .0.display())]
    NotFound(PathBuf),

    /// The files at the path are not a collection this version can read, or are damaged.
    #[error("the collection at {} is corrupt: {detail}", .path.display())]
    Corrupt { path: PathBuf, detail: String },

    /// Two features were added under one identifier.
    #[error("the identifier {0} was given to two features")]
    DuplicateId(u64),

    /// Reading or writing a file failed.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl CollectionError {
    pub(crate) fn corrupt(path: impl Into<PathBuf>, detail: impl Into<String>) -> Self {
        CollectionError::Corrupt {
            path: path.into(),
            detail: detail.into(),
        }
    }
}
