//! A source on a server, read with range requests.

use std::io;

use reqwest::header::{CONTENT_LENGTH, RANGE};
use reqwest::{Client, StatusCode, Url};

use crate::AsyncReadAt;

/// A file named by URL, read a range at a time.
///
/// Each read is one `GET` with a `Range` header, which every object store and static
/// file server answers with the bytes asked for and nothing else. That is what lets a
/// tile server open an archive on a bucket without downloading it, and what makes the
/// number of reads a format needs per tile the number that matters.
///
/// ```no_run
/// use arpentry_io::{AsyncReadAt, Http};
///
/// # async fn read() -> std::io::Result<()> {
/// let archive = Http::new("https://example.com/planet.pmtiles")?;
/// let mut header = [0; 127];
/// archive.read_exact_at(&mut header, 0).await?;
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct Http {
    client: Client,
    url: Url,
}

impl Http {
    /// A source at a URL, with a client of its own.
    ///
    /// # Errors
    ///
    /// Fails if the URL cannot be parsed.
    pub fn new(url: &str) -> io::Result<Self> {
        Http::with_client(Client::new(), url)
    }

    /// A source at a URL, read through a client the caller configured: one shared by
    /// many archives, or one carrying credentials.
    ///
    /// # Errors
    ///
    /// Fails if the URL cannot be parsed.
    pub fn with_client(client: Client, url: &str) -> io::Result<Self> {
        let url = Url::parse(url).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        Ok(Http { client, url })
    }

    /// The URL the source reads.
    #[must_use]
    pub fn url(&self) -> &Url {
        &self.url
    }
}

impl AsyncReadAt for Http {
    async fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let last = offset + (buffer.len() as u64 - 1);
        let response = self
            .client
            .get(self.url.clone())
            .header(RANGE, format!("bytes={offset}-{last}"))
            .send()
            .await
            .map_err(io::Error::other)?;
        match response.status() {
            StatusCode::PARTIAL_CONTENT => {}
            // The server has nothing at this offset: the read is short, not failed.
            StatusCode::RANGE_NOT_SATISFIABLE => return Ok(0),
            // A whole body in answer to a range would be the whole archive; refusing it
            // is what keeps a misconfigured server from turning a tile into a download.
            StatusCode::OK => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("{} does not answer range requests", self.url),
                ));
            }
            status => {
                return Err(io::Error::other(format!("{} answered {status}", self.url)));
            }
        }
        let bytes = response.bytes().await.map_err(io::Error::other)?;
        let n = bytes.len().min(buffer.len());
        buffer[..n].copy_from_slice(&bytes[..n]);
        Ok(n)
    }

    async fn len(&self) -> io::Result<u64> {
        let response = self
            .client
            .head(self.url.clone())
            .send()
            .await
            .map_err(io::Error::other)?;
        if !response.status().is_success() {
            return Err(io::Error::other(format!(
                "{} answered {}",
                self.url,
                response.status()
            )));
        }
        response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()?.parse().ok())
            .ok_or_else(|| io::Error::other(format!("{} does not say its length", self.url)))
    }
}
