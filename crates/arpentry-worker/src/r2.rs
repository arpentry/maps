//! The archive on R2, read a range at a time.

use std::future::Future;
use std::io;

use arpentry_pmtiles::AsyncReadAt;
use worker::send::{SendFuture, SendWrapper};
use worker::{Bucket, Conditional, Range, Result};

use crate::route;

/// One version of an object in a bucket, as a positioned reader: each read is one ranged
/// get.
///
/// A version, not a key. What reads through this -- an archive, a gazetteer -- decodes a
/// header and a directory once and then reads at the offsets they name, which are offsets
/// into the bytes it opened. An upload replaces the bytes under the same key, and a read of
/// the new ones at the old offsets is not an error anyone would see: it is a tile of the
/// wrong place, or of no place, cached at the edge for a year under a URL that promised it
/// would never change. So every read is made on condition that the object is still the one
/// opened, and fails when it is not.
///
/// The positioned reader is stated for many threads, and a Worker runs on one, where the
/// bucket binding is not `Send`. The wrappers assert the one-thread fact, which is what
/// lets the archive reader be written once for a file, a server and a bucket.
pub struct R2 {
    bucket: SendWrapper<Bucket>,
    key: String,
    /// The version opened, as the bucket tags it.
    etag: String,
    /// Its size, read when it is opened, so that a read past the end is answered short
    /// without a request.
    size: u64,
}

impl R2 {
    /// The object at `key` as it is now, or `None` where the bucket holds none.
    pub(crate) async fn find(bucket: Bucket, key: String) -> Result<Option<Self>> {
        let Some(head) = bucket.head(key.clone()).await? else {
            return Ok(None);
        };
        Ok(Some(Self {
            bucket: SendWrapper::new(bucket),
            key,
            etag: head.etag(),
            size: head.size(),
        }))
    }

    /// The version opened, as every URL under it names it.
    #[must_use]
    pub fn generation(&self) -> String {
        route::generation(&self.etag)
    }
}

impl AsyncReadAt for R2 {
    fn read_at(
        &self,
        buffer: &mut [u8],
        offset: u64,
    ) -> impl Future<Output = io::Result<usize>> + Send {
        SendFuture::new(async move {
            if buffer.is_empty() || offset >= self.size {
                return Ok(0);
            }
            let length = (buffer.len() as u64).min(self.size - offset);
            let object = self
                .bucket
                .get(self.key.clone())
                .range(Range::OffsetWithLength { offset, length })
                .only_if(Conditional {
                    etag_matches: Some(self.etag.clone()),
                    ..Conditional::default()
                })
                .execute()
                .await
                .map_err(|error| io::Error::other(error.to_string()))?;
            let Some(object) = object else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{} is no longer in the bucket", self.key),
                ));
            };
            // The bucket answers a failed condition with the object's metadata and no body.
            // The range asked for is never empty, so no body means only that.
            let Some(body) = object.body() else {
                return Err(io::Error::other(format!(
                    "{} was replaced after this isolate opened it",
                    self.key
                )));
            };
            let bytes = body
                .bytes()
                .await
                .map_err(|error| io::Error::other(error.to_string()))?;
            let n = bytes.len().min(buffer.len());
            buffer[..n].copy_from_slice(&bytes[..n]);
            Ok(n)
        })
    }

    fn len(&self) -> impl Future<Output = io::Result<u64>> + Send {
        SendFuture::new(async move { Ok(self.size) })
    }
}

impl std::fmt::Debug for R2 {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("R2")
            .field("key", &self.key)
            .field("etag", &self.etag)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}
