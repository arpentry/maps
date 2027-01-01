//! The Parquet reader's view of a positioned source.

use std::io::{self, BufReader, Read};
use std::sync::Arc;

use arpentry_io::ReadAt;
use bytes::Bytes;
use parquet::file::reader::{ChunkReader, Length};

/// A source the Parquet reader asks for its footer and its pages by offset, which is what
/// [`ReadAt`] answers.
///
/// The reader takes the length as a fact rather than as a read that may fail, so it is read
/// once, when the file is opened. A source is shared, not copied, when it is cloned: the
/// readers of a file's row groups read the one file.
#[derive(Clone)]
pub(crate) struct Source {
    inner: Arc<dyn ReadAt>,
    len: u64,
}

impl Source {
    pub(crate) fn new(inner: impl ReadAt + 'static) -> io::Result<Self> {
        let len = inner.len()?;
        Ok(Self {
            inner: Arc::new(inner),
            len,
        })
    }
}

impl Length for Source {
    fn len(&self) -> u64 {
        self.len
    }
}

impl ChunkReader for Source {
    /// A page header is a few small reads of a Thrift structure, so they come out of a
    /// buffer rather than each from the source.
    type T = BufReader<Stream>;

    fn get_read(&self, start: u64) -> parquet::errors::Result<Self::T> {
        Ok(BufReader::new(Stream {
            source: Arc::clone(&self.inner),
            position: start,
        }))
    }

    fn get_bytes(&self, start: u64, length: usize) -> parquet::errors::Result<Bytes> {
        // Asked for by the footer, whose word is not taken for how much memory to find.
        let end = u64::try_from(length)
            .ok()
            .and_then(|length| start.checked_add(length));
        if end.is_none_or(|end| end > self.len) {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        let mut buffer = vec![0; length];
        self.inner.read_exact_at(&mut buffer, start)?;
        Ok(buffer.into())
    }
}

/// The bytes of a source from an offset on.
pub(crate) struct Stream {
    source: Arc<dyn ReadAt>,
    position: u64,
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = self.source.read_at(buffer, self.position)?;
        self.position += n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The footer says where a page is and how long, and a corrupt one says anything.
    #[test]
    fn a_page_past_the_end_is_refused_before_it_is_allocated() {
        let source = Source::new(vec![7; 16]).unwrap();
        assert_eq!(source.get_bytes(8, 8).unwrap(), vec![7; 8]);
        assert!(source.get_bytes(8, 9).is_err());
        assert!(source.get_bytes(8, usize::MAX).is_err());
        assert!(source.get_bytes(u64::MAX, 8).is_err());
    }
}
