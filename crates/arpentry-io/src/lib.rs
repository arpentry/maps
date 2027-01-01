//! Where a reader gets its bytes.
//!
//! A file format that is addressed rather than streamed -- a header says where an index
//! is, the index says where a record is, and each of those is a read of a known length at
//! a known offset -- needs one thing of its source: a positioned read. This crate states
//! that one thing twice, as [`ReadAt`] for code that blocks and [`AsyncReadAt`] for code
//! that awaits, so that every reader in the workspace is written over the capability, and
//! a file, a memory map, a byte slice in a test and a range-request client are each an
//! implementation of it rather than a special case in the reader.
//!
//! Every sync source is an async one that answers at once, which is right for bytes in
//! memory. A file is better read on the blocking pool, which is what [`Blocking`] does
//! behind the `tokio` feature; an archive on a server is [`Http`], behind `http`. A section
//! of any of them read as a source of its own is a [`Slice`].
//!
//! ```
//! use arpentry_io::ReadAt;
//!
//! /// Whether a source is a PMTiles archive, wherever its bytes are.
//! fn is_archive(source: &impl ReadAt) -> std::io::Result<bool> {
//!     let mut magic = [0; 7];
//!     source.read_exact_at(&mut magic, 0)?;
//!     Ok(&magic == b"PMTiles")
//! }
//!
//! assert!(is_archive(&b"PMTiles\x03 and so on".to_vec())?);
//! # Ok::<(), std::io::Error>(())
//! ```

#[cfg(feature = "tokio")]
mod blocking;
#[cfg(feature = "http")]
mod http;
mod slice;

use std::fs::File;
use std::future::Future;
use std::io;
use std::sync::Arc;

#[cfg(feature = "tokio")]
pub use blocking::Blocking;
#[cfg(feature = "http")]
pub use http::Http;
pub use slice::Slice;

/// A source that can be read at an offset, by several threads at once.
///
/// [`read_at`](Self::read_at) is the primitive, with the contract of `pread`: it may return
/// fewer bytes than asked for, and returns zero only at or past the end. A reader that
/// knows how much it wants calls [`read_exact_at`](Self::read_exact_at), and one that
/// wants "the first 16 KB, or the whole thing if it is shorter" calls `read_at` once.
///
/// Implementing it for a new source is the whole extension point:
///
/// ```
/// # use std::io;
/// # use arpentry_io::ReadAt;
/// struct Zeroes(u64);
///
/// impl ReadAt for Zeroes {
///     fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
///         let available = usize::try_from(self.0.saturating_sub(offset)).unwrap_or(usize::MAX);
///         let n = buffer.len().min(available);
///         buffer[..n].fill(0);
///         Ok(n)
///     }
///
///     fn len(&self) -> io::Result<u64> {
///         Ok(self.0)
///     }
/// }
/// ```
pub trait ReadAt: Send + Sync {
    /// Reads from `offset` into the start of the buffer and returns how many bytes it read.
    ///
    /// Takes `&self` because that is what makes a reader parallel: any number of threads
    /// may read different parts of one source at the same time. A short read is not an
    /// error; a read of zero bytes into a non-empty buffer means `offset` is at or past
    /// the end.
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read at that offset.
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize>;

    /// The number of bytes the source holds.
    ///
    /// # Errors
    ///
    /// Fails if the size cannot be determined.
    fn len(&self) -> io::Result<u64>;

    /// Fills the whole buffer from `offset`.
    ///
    /// # Errors
    ///
    /// Fails with [`io::ErrorKind::UnexpectedEof`] if the source ends before the buffer is
    /// full, and with whatever `read_at` fails with otherwise.
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        let mut filled = 0;
        while filled < buffer.len() {
            let n = self.read_at(&mut buffer[filled..], offset + filled as u64)?;
            if n == 0 {
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
            }
            filled += n;
        }
        Ok(())
    }

    /// Whether the source is empty.
    ///
    /// # Errors
    ///
    /// Fails if the size cannot be determined.
    fn is_empty(&self) -> io::Result<bool> {
        Ok(self.len()? == 0)
    }
}

/// A source that can be read at an offset by awaiting, from several tasks at once.
///
/// The same contract as [`ReadAt`], for a source whose bytes come down a wire: a read
/// that may be short, and a length. Every [`ReadAt`] is one of these already, answering
/// on the calling task; a source that blocks belongs behind [`Blocking`].
pub trait AsyncReadAt: Send + Sync {
    /// Reads from `offset` into the start of the buffer and returns how many bytes it
    /// read, with the contract of [`ReadAt::read_at`].
    ///
    /// # Errors
    ///
    /// Fails if the source cannot be read at that offset.
    fn read_at(
        &self,
        buffer: &mut [u8],
        offset: u64,
    ) -> impl Future<Output = io::Result<usize>> + Send;

    /// The number of bytes the source holds.
    ///
    /// # Errors
    ///
    /// Fails if the size cannot be determined.
    fn len(&self) -> impl Future<Output = io::Result<u64>> + Send;

    /// Whether the source is empty.
    ///
    /// # Errors
    ///
    /// Fails if the size cannot be determined.
    fn is_empty(&self) -> impl Future<Output = io::Result<bool>> + Send {
        async move { Ok(self.len().await? == 0) }
    }

    /// Fills the whole buffer from `offset`.
    ///
    /// # Errors
    ///
    /// Fails with [`io::ErrorKind::UnexpectedEof`] if the source ends before the buffer
    /// is full, and with whatever `read_at` fails with otherwise.
    fn read_exact_at(
        &self,
        buffer: &mut [u8],
        offset: u64,
    ) -> impl Future<Output = io::Result<()>> + Send {
        async move {
            let mut filled = 0;
            while filled < buffer.len() {
                let n = self
                    .read_at(&mut buffer[filled..], offset + filled as u64)
                    .await?;
                if n == 0 {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                filled += n;
            }
            Ok(())
        }
    }
}

/// A source that answers at once is a source that can be awaited: it reads on the call,
/// and hands back a future that is already done.
impl<T: ReadAt + ?Sized> AsyncReadAt for T {
    fn read_at(
        &self,
        buffer: &mut [u8],
        offset: u64,
    ) -> impl Future<Output = io::Result<usize>> + Send {
        std::future::ready(ReadAt::read_at(self, buffer, offset))
    }

    fn len(&self) -> impl Future<Output = io::Result<u64>> + Send {
        std::future::ready(ReadAt::len(self))
    }
}

impl ReadAt for File {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        file_read_at(self, buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }
}

/// A source already in memory: a fixture, a small file read whole, or a memory map, which
/// derefs to a slice.
impl ReadAt for [u8] {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(self.len());
        let n = buffer.len().min(self.len() - start);
        buffer[..n].copy_from_slice(&self[start..start + n]);
        Ok(n)
    }

    fn len(&self) -> io::Result<u64> {
        Ok(<[u8]>::len(self) as u64)
    }
}

impl ReadAt for Vec<u8> {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        ReadAt::read_at(self.as_slice(), buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        ReadAt::len(self.as_slice())
    }
}

/// A shared source is a source, so that one open file can back several readers.
impl<T: ReadAt + ?Sized> ReadAt for Arc<T> {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        (**self).read_at(buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        (**self).len()
    }
}

impl<T: ReadAt + ?Sized> ReadAt for &T {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        (**self).read_at(buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        (**self).len()
    }
}

#[cfg(unix)]
fn file_read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}

#[cfg(windows)]
fn file_read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}

/// A target with no positioned read of its own. Correct, but it moves the cursor, so a
/// reader over it is no faster than reading the file straight through.
#[cfg(not(any(unix, windows)))]
fn file_read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = file;
    file.seek(SeekFrom::Start(offset))?;
    file.read(buffer)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Both traits are in scope here, so calls name the one they mean.

    #[test]
    fn slice_reads_are_short_at_the_end() {
        let source: &[u8] = &[1, 2, 3, 4, 5];
        let mut buffer = [0; 4];
        assert_eq!(ReadAt::read_at(source, &mut buffer, 3).unwrap(), 2);
        assert_eq!(&buffer[..2], &[4, 5]);
        assert_eq!(ReadAt::read_at(source, &mut buffer, 5).unwrap(), 0);
        assert_eq!(ReadAt::read_at(source, &mut buffer, 99).unwrap(), 0);
    }

    #[test]
    fn exact_reads_fail_past_the_end() {
        let source = vec![1, 2, 3];
        let mut buffer = [0; 2];
        ReadAt::read_exact_at(&source, &mut buffer, 1).unwrap();
        assert_eq!(buffer, [2, 3]);
        let error = ReadAt::read_exact_at(&source, &mut buffer, 2).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn files_read_at_an_offset() {
        let directory = std::env::temp_dir().join(format!("arpentry-io-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("bytes");
        std::fs::write(&path, b"hello world").unwrap();
        let file = File::open(&path).unwrap();
        let mut buffer = [0; 5];
        ReadAt::read_exact_at(&file, &mut buffer, 6).unwrap();
        assert_eq!(&buffer, b"world");
        assert_eq!(ReadAt::len(&file).unwrap(), 11);
        std::fs::remove_dir_all(&directory).unwrap();
    }

    #[tokio::test]
    async fn a_sync_source_is_an_async_one() {
        let source = vec![1, 2, 3, 4];
        let mut buffer = [0; 2];
        AsyncReadAt::read_exact_at(&source, &mut buffer, 2)
            .await
            .unwrap();
        assert_eq!(buffer, [3, 4]);
        assert_eq!(AsyncReadAt::len(&source).await.unwrap(), 4);
    }
}
