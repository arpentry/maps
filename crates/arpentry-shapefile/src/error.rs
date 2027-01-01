//! What can stop a read.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Anything that can go wrong while reading a shapefile.
///
/// A file that is not a shapefile, a record that describes more than it carries, and a
/// column or a shape of a kind this reader does not decode are told apart, so that a caller
/// can say which of them it met; an I/O failure carries the path when there is one to name.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// One of the files of the shapefile cannot be opened.
    #[error("cannot open {path}")]
    Open {
        /// The file that could not be opened.
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    /// A file could not be read.
    #[error("i/o error")]
    Io(#[from] io::Error),

    /// The `.shp` file does not start with the file code of the specification.
    #[error("not a shapefile: the file code of the header is not 9994")]
    NotAShapefile,

    /// A file parsed but says something the format does not allow, such as a record that
    /// declares more content than the file holds, or a table whose columns never end.
    #[error("malformed {part}: {detail}")]
    Malformed {
        /// The file the fault was found in.
        part: Part,
        /// What was wrong with it.
        detail: String,
    },

    /// A record holds a multipatch, a mesh of triangle strips and fans, which has no
    /// counterpart among the geometries this reader produces.
    #[error("record {record} is a multipatch, which this reader does not decode")]
    Multipatch {
        /// The number of the record, as the file counts them.
        record: u32,
    },

    /// A column of the table has a type the reader does not decode.
    #[error("column {name} has the unsupported type '{code}'")]
    UnsupportedColumn {
        /// The name of the column.
        name: String,
        /// The type code the table stores for it.
        code: char,
    },
}

impl Error {
    pub(crate) fn malformed(part: Part, detail: impl Into<String>) -> Self {
        Error::Malformed {
            part,
            detail: detail.into(),
        }
    }
}

/// The file an [`Error::Malformed`] was reported against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The `.shp` file, which holds the geometries.
    Shapes,
    /// The `.dbf` table, which holds the attributes.
    Table,
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Part::Shapes => ".shp file",
            Part::Table => ".dbf table",
        })
    }
}

/// The result of reading a shapefile.
pub type Result<T> = std::result::Result<T, Error>;
