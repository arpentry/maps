//! A range of another source, read as a source of its own.

use std::future::Future;
use std::io;
use std::sync::Arc;

use crate::AsyncReadAt;

/// The `len` bytes of a source from `offset` on, read as a source of their own: offset zero is
/// the source's `offset`, and the end is `len` bytes on.
///
/// For a format that holds another: an archive whose sections include a whole tile archive,
/// opened over its section by a reader that knows nothing of what surrounds it. The source is
/// shared, so the archive holding the section and the reader of the section read through one
/// opening of it.
#[derive(Debug)]
pub struct Slice<S> {
    source: Arc<S>,
    offset: u64,
    len: u64,
}

impl<S> Slice<S> {
    /// The `len` bytes of `source` from `offset` on. Nothing is read: a range past the end of
    /// the source reads as short as the source is.
    pub fn new(source: Arc<S>, offset: u64, len: u64) -> Self {
        Self {
            source,
            offset,
            len,
        }
    }
}

impl<S: AsyncReadAt> AsyncReadAt for Slice<S> {
    fn read_at(
        &self,
        buffer: &mut [u8],
        offset: u64,
    ) -> impl Future<Output = io::Result<usize>> + Send {
        // Never past the slice's end, whatever the buffer's size: the bytes after it are
        // another section's.
        let left = self.len.saturating_sub(offset);
        let wanted = usize::try_from(left)
            .unwrap_or(usize::MAX)
            .min(buffer.len());
        let at = self.offset.saturating_add(offset);
        async move {
            if wanted == 0 {
                return Ok(0);
            }
            self.source.read_at(&mut buffer[..wanted], at).await
        }
    }

    fn len(&self) -> impl Future<Output = io::Result<u64>> + Send {
        std::future::ready(Ok(self.len))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_its_range_and_nothing_past_it() {
        let source = Arc::new(b"headerTILESrest".to_vec());
        let tiles = Slice::new(Arc::clone(&source), 6, 5);
        assert_eq!(tiles.len().await.unwrap(), 5);

        let mut buffer = [0; 5];
        tiles.read_exact_at(&mut buffer, 0).await.unwrap();
        assert_eq!(&buffer, b"TILES");

        let mut wide = [0; 16];
        assert_eq!(
            tiles.read_at(&mut wide, 3).await.unwrap(),
            2,
            "short at the end"
        );
        assert_eq!(&wide[..2], b"ES");
        assert_eq!(tiles.read_at(&mut wide, 5).await.unwrap(), 0);
        assert_eq!(tiles.read_at(&mut wide, 99).await.unwrap(), 0);
        let error = tiles.read_exact_at(&mut buffer, 1).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
