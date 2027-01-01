//! An archive read from end to end, where a query reads a few shards of it.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

use arpentry_io::ReadAt;

use crate::archive::{Directories, HEADER, Header, VERSION};
use crate::entry::Entry;
use crate::error::{Error, Result};
use crate::shard::Shard;

/// Every entry of the gazetteer at `archive`, the most prominent tier first, each once.
///
/// What an archive was built from, read back out of it: the landmarks it was given are not
/// among them. The archive has to be of the format written today, since an older one does
/// not say all there is to say of an entry.
///
/// # Errors
///
/// When the archive cannot be opened, and as an item when a part of it cannot be read.
pub fn entries(archive: &Path) -> Result<impl Iterator<Item = Result<Entry>> + use<>> {
    let whole = Whole::open(archive)?;
    let shards: Vec<Range<u64>> = whole
        .directories
        .shards
        .slots()
        .iter()
        .map(|slot| slot.stored())
        .collect();
    Ok(shards.into_iter().flat_map(move |stored| {
        let (shard, failed) = match whole.shard(&stored) {
            Ok(shard) => (Some(shard), None),
            Err(error) => (None, Some(Err(error))),
        };
        let held = shard.into_iter().flat_map(|shard| {
            // As a query does, past a record that does not decode.
            let indices: Vec<u32> = shard.heads().map(|head| head.index).collect();
            indices
                .into_iter()
                .filter_map(move |index| shard.entry(index).map(Ok))
        });
        failed.into_iter().chain(held)
    }))
}

/// An archive in a file, with its directories.
pub(crate) struct Whole {
    file: File,
    pub(crate) directories: Directories,
    /// How many entries it says it holds.
    pub(crate) entries: u64,
}

impl Whole {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let mut head = [0u8; HEADER];
        file.read_exact_at(&mut head, 0)?;
        let header = Header::decode(&head)?;
        if header.version != VERSION {
            return Err(Error::UnsupportedVersion(header.version));
        }
        let stored = Directories::stored(&header, ReadAt::len(&file)?)?;
        let bytes = read(&file, &stored)?;
        Ok(Self {
            directories: Directories::decode(&header, &bytes)?,
            entries: header.entries,
            file,
        })
    }

    /// The shard lying in `stored`, opened.
    pub(crate) fn shard(&self, stored: &Range<u64>) -> Result<Shard> {
        Shard::open(&read(&self.file, stored)?, VERSION)
    }

    /// Writes the bytes lying in `stored` to `out`, as they lie.
    pub(crate) fn copy(&self, stored: Range<u64>, out: &mut impl Write) -> Result<()> {
        let mut file = &self.file;
        file.seek(SeekFrom::Start(stored.start))?;
        let length = stored.end - stored.start;
        if io::copy(&mut file.take(length), out)? < length {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        Ok(())
    }
}

fn read(file: &File, stored: &Range<u64>) -> Result<Vec<u8>> {
    let length = usize::try_from(stored.end - stored.start).map_err(|_| Error::Malformed {
        detail: "a part larger than this machine can hold".to_owned(),
    })?;
    let mut bytes = vec![0u8; length];
    file.read_exact_at(&mut bytes, stored.start)?;
    Ok(bytes)
}
