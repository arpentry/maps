//! What can stop a read.

use std::io;
use std::path::PathBuf;

/// Anything that can go wrong while reading a GeoParquet file.
///
/// A file that is not Parquet, a Parquet file that is not GeoParquet, a geometry column in an
/// encoding this reader does not decode, and a geometry that does not decode are told apart,
/// so that a caller can say which of them it met.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The file cannot be opened.
    #[error("cannot open {path}")]
    Open {
        /// The file that could not be opened.
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// The source could not be read.
    #[error("i/o error")]
    Io(#[from] io::Error),

    /// The file is not Parquet, or its pages cannot be read.
    #[error("cannot read the Parquet file")]
    Parquet(#[from] parquet::errors::ParquetError),

    /// The file is Parquet but carries no `geo` metadata, so no column is known to hold
    /// geometries.
    #[error("not a GeoParquet file: it carries no `geo` metadata")]
    NotGeoParquet,

    /// The `geo` metadata says something the specification does not allow, such as a
    /// primary column the table does not have.
    #[error("malformed `geo` metadata: {0}")]
    Metadata(String),

    /// The geometry column is in an encoding other than well-known binary.
    #[error("the geometry column is encoded as {0}, and only WKB is read")]
    UnsupportedEncoding(String),

    /// A geometry is not well-known binary this reader decodes.
    #[error("row {row}: the geometry is not well-known binary: {reason}")]
    Wkb {
        /// The row, counted from zero.
        row: u64,
        /// What is wrong with it.
        reason: &'static str,
    },
}

/// The result of reading a GeoParquet file.
pub type Result<T> = std::result::Result<T, Error>;
