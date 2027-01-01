//! The dumps the commands read: files of millions of records, gzipped as they are published.

use std::fs::File;
use std::io::{self, BufRead, BufReader, IsTerminal, Read};
use std::path::Path;

use anyhow::{Context, Result};

/// A dump, decompressed when its name says it is gzipped, and counted through as it is
/// read so that a terminal shows how far an hour's pass has come.
///
/// # Errors
///
/// When the file cannot be opened.
pub fn dump(path: &Path) -> Result<Box<dyn BufRead>> {
    let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let size = file.metadata()?.len();
    let name = path.display().to_string();
    let counted = Counted {
        inner: file,
        read: 0,
        size,
        shown: 0,
        name,
        show: io::stderr().is_terminal(),
    };
    let reader: Box<dyn Read> = if path.extension().is_some_and(|extension| extension == "gz") {
        // A dump may be written in several gzip members, which a plain decoder stops at.
        Box::new(flate2::read::MultiGzDecoder::new(BufReader::new(counted)))
    } else {
        Box::new(counted)
    };
    Ok(Box::new(BufReader::with_capacity(1 << 20, reader)))
}

/// A reader that says, on a terminal, how much of its file has been read.
struct Counted {
    inner: File,
    read: u64,
    size: u64,
    /// The last percentage shown.
    shown: u64,
    name: String,
    show: bool,
}

impl Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buffer)?;
        self.read += n as u64;
        let percent = (self.read * 100).checked_div(self.size).unwrap_or(100);
        if self.show && percent > self.shown {
            self.shown = percent;
            eprint!("\rreading {}: {percent}%", self.name);
            if percent >= 100 {
                eprintln!();
            }
        }
        Ok(n)
    }
}
