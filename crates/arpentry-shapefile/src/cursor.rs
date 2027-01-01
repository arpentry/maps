//! Sequential reads over a positioned source.

use std::io;

use arpentry_io::ReadAt;

/// How much is read from the source at once. A record is small next to it, so a file of
/// many small records costs a read per chunk rather than a read per record.
const CHUNK: usize = 64 * 1024;

/// A position in a source, moved forward by what is taken from it.
///
/// Both files of a shapefile are read from front to back, and what a record declares about
/// itself is what moves the position past it. The bytes come through a buffer refilled a
/// chunk at a time, so the source, which answers a read at an offset, is asked once per
/// chunk rather than once per field.
#[derive(Debug)]
pub(crate) struct Cursor<S> {
    source: S,
    /// The offset in the source of the first byte of the buffer.
    base: u64,
    buffer: Vec<u8>,
    /// The first byte of the buffer not taken yet.
    start: usize,
}

impl<S: ReadAt> Cursor<S> {
    pub(crate) fn new(source: S, position: u64) -> Self {
        Self {
            source,
            base: position,
            buffer: Vec::new(),
            start: 0,
        }
    }

    /// The offset in the source of the next byte to take.
    pub(crate) fn position(&self) -> u64 {
        self.base + self.start as u64
    }

    /// The next `len` bytes, read from the source as needed.
    ///
    /// Fails with [`io::ErrorKind::UnexpectedEof`] when the source ends before them, in
    /// which case the position does not move.
    pub(crate) fn take(&mut self, len: usize) -> io::Result<&[u8]> {
        if self.buffer.len() - self.start < len {
            self.fill(len)?;
        }
        let bytes = &self.buffer[self.start..self.start + len];
        self.start += len;
        Ok(bytes)
    }

    /// Refills the buffer so that it holds at least `len` bytes from the position on, and
    /// as much more as one chunk allows.
    fn fill(&mut self, len: usize) -> io::Result<()> {
        self.buffer.drain(..self.start);
        self.base += self.start as u64;
        self.start = 0;
        let mut filled = self.buffer.len();
        self.buffer.resize(len.max(CHUNK), 0);
        while filled < len {
            let offset = self.base + filled as u64;
            let n = self.source.read_at(&mut self.buffer[filled..], offset)?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        self.buffer.truncate(filled);
        if filled < len {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(())
    }
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    reason = "the fixture's bytes are counted modulo 251"
)]
mod tests {
    use super::*;

    #[test]
    fn takes_bytes_in_order_across_chunks() {
        let source: Vec<u8> = (0..(CHUNK * 2 + 10)).map(|i| (i % 251) as u8).collect();
        let mut cursor = Cursor::new(source.as_slice(), 3);
        assert_eq!(cursor.take(2).unwrap(), &source[3..5]);
        assert_eq!(cursor.position(), 5);
        // Longer than what is left of the first chunk, and than a chunk.
        assert_eq!(cursor.take(CHUNK + 100).unwrap(), &source[5..CHUNK + 105]);
        assert_eq!(cursor.take(CHUNK - 95).unwrap(), &source[CHUNK + 105..]);
        assert_eq!(cursor.position(), source.len() as u64);
        assert_eq!(cursor.take(0).unwrap(), &[] as &[u8]);
    }

    #[test]
    fn fails_short_of_the_end_and_stays_put() {
        let source = vec![1u8, 2, 3];
        let mut cursor = Cursor::new(source.as_slice(), 1);
        let error = cursor.take(3).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(cursor.position(), 1);
        assert_eq!(cursor.take(2).unwrap(), &[2, 3]);
    }
}
