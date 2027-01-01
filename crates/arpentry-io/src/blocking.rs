//! A sync source read from the blocking pool.

use std::io;
use std::sync::Arc;

use crate::{AsyncReadAt, ReadAt};

/// A [`ReadAt`] answered on tokio's blocking pool, so that a file read does not stall
/// the task that asked for it.
///
/// Bytes already in memory need no such thing: every [`ReadAt`] is already an
/// [`AsyncReadAt`] that answers inline. This is for a source that may wait on a disk.
///
/// ```no_run
/// use arpentry_io::{AsyncReadAt, Blocking};
///
/// # async fn read() -> std::io::Result<()> {
/// let file = Blocking::new(std::fs::File::open("planet.pmtiles")?);
/// let mut header = [0; 127];
/// file.read_exact_at(&mut header, 0).await?;
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Blocking<S: ?Sized> {
    source: Arc<S>,
}

impl<S> Blocking<S> {
    /// Wraps a source.
    pub fn new(source: S) -> Self {
        Blocking {
            source: Arc::new(source),
        }
    }
}

impl<S: ?Sized> Clone for Blocking<S> {
    fn clone(&self) -> Self {
        Blocking {
            source: Arc::clone(&self.source),
        }
    }
}

impl<S: ReadAt + ?Sized + 'static> AsyncReadAt for Blocking<S> {
    /// The read happens into a buffer of its own, since the caller's cannot cross into
    /// the pool; the copy back is the price of not blocking.
    async fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        let source = Arc::clone(&self.source);
        let mut owned = vec![0; buffer.len()];
        let (owned, n) = tokio::task::spawn_blocking(move || {
            let n = ReadAt::read_at(&*source, &mut owned, offset)?;
            Ok::<_, io::Error>((owned, n))
        })
        .await
        .map_err(io::Error::other)??;
        buffer[..n].copy_from_slice(&owned[..n]);
        Ok(n)
    }

    async fn len(&self) -> io::Result<u64> {
        let source = Arc::clone(&self.source);
        tokio::task::spawn_blocking(move || ReadAt::len(&*source))
            .await
            .map_err(io::Error::other)?
    }
}
