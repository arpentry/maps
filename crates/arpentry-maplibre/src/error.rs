//! The failures this crate reports.

/// Anything that can go wrong reading a tile, an expression or a map document.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// A document could not be read or written as JSON, or says something the format does
    /// not allow; the message says what, and where.
    #[error("malformed json: {0}")]
    Json(#[from] serde_json::Error),

    /// A vector tile does not follow the specification: a truncated message, a geometry
    /// with no coordinates, a tag pointing past the end of a layer's keys.
    #[error("malformed vector tile: {0}")]
    Malformed(String),

    /// An expression cannot be evaluated against a feature: it reads the zoom, which a
    /// feature does not have, or it is one this crate does not model.
    #[error("unsupported expression: {0}")]
    Unsupported(String),

    /// A map document says something the format does not allow, or asks for something
    /// that cannot be compiled. The message says which member, in the document's words.
    #[error("{0}")]
    Invalid(String),
}

impl Error {
    pub(crate) fn malformed(detail: impl Into<String>) -> Self {
        Error::Malformed(detail.into())
    }

    pub(crate) fn invalid(detail: impl Into<String>) -> Self {
        Error::Invalid(detail.into())
    }
}

/// The result of anything in this crate that can fail.
pub type Result<T> = std::result::Result<T, Error>;
