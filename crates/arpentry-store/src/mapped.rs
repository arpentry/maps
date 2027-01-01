//! A file that is written once and then read in place.

use std::fs::File;
use std::io;
use std::ops::Deref;
use std::path::Path;

use crate::memory::map_read_only;

/// The bytes of a file, mapped whole and read-only.
///
/// The other collections here grow a file a segment at a time, because they are written as
/// they are read. This is for the opposite case: a file that was finished before anyone read
/// it -- an index built once, a table of records sorted once -- and that is read in place
/// from then on, by as many threads as ask. There is nothing to grow, so there are no
/// segments: the file is one slice, and a record can be borrowed from it wherever it lies.
///
/// # Contract
///
/// The file must not change while it is mapped. That is not a rule this type can check; it
/// is the rule the files it is meant for already follow. They are written under a temporary
/// name and renamed into place, and a newer version is renamed over the old name rather than
/// written into the old file, which leaves the file an existing mapping reads untouched.
///
/// ```
/// # use arpentry_store::Mapped;
/// # let directory = tempfile::tempdir()?;
/// let path = directory.path().join("table");
/// std::fs::write(&path, b"written once")?;
/// let table = Mapped::open(&path)?;
/// assert_eq!(&table[..7], b"written");
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct Mapped {
    /// `None` for an empty file, which cannot be mapped on every platform and needs no
    /// mapping to read.
    map: Option<memmap2::Mmap>,
}

impl Mapped {
    /// Maps a file for reading.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened or mapped.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let map = if file.metadata()?.len() == 0 {
            None
        } else {
            Some(map_read_only(&file)?)
        };
        Ok(Self { map })
    }

    /// The bytes of the file.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        self.map.as_deref().unwrap_or_default()
    }
}

impl Deref for Mapped {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes()
    }
}

impl std::fmt::Debug for Mapped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Mapped")
            .field("len", &self.bytes().len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_file_is_an_empty_slice() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("empty");
        std::fs::write(&path, b"").unwrap();
        assert!(Mapped::open(&path).unwrap().is_empty());
    }

    #[test]
    fn a_renamed_replacement_leaves_the_mapping_as_it_was() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("table");
        std::fs::write(&path, b"first").unwrap();
        let first = Mapped::open(&path).unwrap();

        let replacement = directory.path().join("table.tmp");
        std::fs::write(&replacement, b"second").unwrap();
        std::fs::rename(&replacement, &path).unwrap();

        assert_eq!(first.bytes(), b"first");
        assert_eq!(Mapped::open(&path).unwrap().bytes(), b"second");
    }
}
