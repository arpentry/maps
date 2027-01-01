//! The HTTP source against a server of this test's own.
//!
//! A few dozen lines of HTTP/1.1 are enough to answer a range request the way an object
//! store does, and keep the test free of a server framework.

#![cfg(feature = "http")]

use std::io;

use arpentry_io::{AsyncReadAt, Http};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// Serves `body` at `/file`, with range support or without, and everything else with
/// 404. Returns the base URL.
async fn serve(body: &'static [u8], ranges: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut reader = BufReader::new(socket);
                let mut request = String::new();
                reader.read_line(&mut request).await.unwrap();
                let mut range = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("range: bytes=") {
                        let (start, end) = value.trim().split_once('-').unwrap();
                        range = Some((
                            start.parse::<usize>().unwrap(),
                            end.parse::<usize>().unwrap(),
                        ));
                    }
                }
                let mut socket = reader.into_inner();
                let words: Vec<&str> = request.split_whitespace().collect();
                let (method, path) = (words[0], words[1]);
                let (status, slice) = match (path, range) {
                    ("/file", Some((start, _))) if ranges && start >= body.len() => {
                        ("416 Range Not Satisfiable", &body[..0])
                    }
                    ("/file", Some((start, end))) if ranges => (
                        "206 Partial Content",
                        &body[start..=end.min(body.len() - 1)],
                    ),
                    ("/file", _) => ("200 OK", body),
                    _ => ("404 Not Found", &body[..0]),
                };
                let mut response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
                    slice.len()
                )
                .into_bytes();
                if method != "HEAD" {
                    response.extend_from_slice(slice);
                }
                socket.write_all(&response).await.unwrap();
                socket.shutdown().await.ok();
                let mut rest = Vec::new();
                socket.read_to_end(&mut rest).await.ok();
            });
        }
    });
    format!("http://{address}")
}

const BODY: &[u8] = b"0123456789abcdef";

#[tokio::test]
async fn reads_a_range() {
    let base = serve(BODY, true).await;
    let source = Http::new(&format!("{base}/file")).unwrap();
    let mut buffer = [0; 4];
    assert_eq!(source.read_at(&mut buffer, 10).await.unwrap(), 4);
    assert_eq!(&buffer, b"abcd");
    source.read_exact_at(&mut buffer, 0).await.unwrap();
    assert_eq!(&buffer, b"0123");
}

#[tokio::test]
async fn reads_are_short_at_the_end() {
    let base = serve(BODY, true).await;
    let source = Http::new(&format!("{base}/file")).unwrap();
    let mut buffer = [0; 8];
    assert_eq!(source.read_at(&mut buffer, 12).await.unwrap(), 4);
    assert_eq!(&buffer[..4], b"cdef");
    assert_eq!(source.read_at(&mut buffer, 16).await.unwrap(), 0);
    assert_eq!(source.read_at(&mut buffer, 100).await.unwrap(), 0);
    let error = source.read_exact_at(&mut buffer, 12).await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
}

#[tokio::test]
async fn knows_its_length() {
    let base = serve(BODY, true).await;
    let source = Http::new(&format!("{base}/file")).unwrap();
    assert_eq!(source.len().await.unwrap(), 16);
}

#[tokio::test]
async fn refuses_a_server_without_ranges() {
    let base = serve(BODY, false).await;
    let source = Http::new(&format!("{base}/file")).unwrap();
    let mut buffer = [0; 4];
    let error = source.read_at(&mut buffer, 0).await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[tokio::test]
async fn reports_a_missing_file() {
    let base = serve(BODY, true).await;
    let source = Http::new(&format!("{base}/missing")).unwrap();
    let mut buffer = [0; 4];
    assert!(source.read_at(&mut buffer, 0).await.is_err());
    assert!(source.len().await.is_err());
}

#[test]
fn rejects_a_bad_url() {
    assert!(Http::new("not a url").is_err());
}
