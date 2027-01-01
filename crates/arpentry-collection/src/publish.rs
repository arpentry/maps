//! Where a collection's files live, and how a new one replaces the old.
//!
//! A collection is a name in a data directory. On Unix the name is a symbolic link to the
//! directory of one *generation* of the collection, `.<name>.<generation>`, and a writer
//! publishes by building the next generation beside it and renaming a new link over the
//! name. A rename is atomic, so a reader that resolves the name sees the old generation or
//! the new one, whole, and one that already opened the old one keeps reading it: its files
//! are unlinked once nothing points at them, and the kernel keeps them while they are open.
//!
//! Without symbolic links the name is the directory itself, and the old one is moved aside
//! before the new one is moved in, which leaves a moment where there is neither.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::CollectionError;

/// Whether a name is one a collection can have: lowercase letters, digits, `_` and `.`,
/// not starting with `.`, which is the prefix of what a writer is building.
pub fn check_name(name: &str) -> Result<(), CollectionError> {
    let valid = !name.is_empty()
        && !name.starts_with('.')
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.".contains(&byte)
        });
    if valid {
        Ok(())
    } else {
        Err(CollectionError::InvalidName(name.to_owned()))
    }
}

/// The name of the collection at a path, checked.
pub(crate) fn name_of(target: &Path) -> Result<String, CollectionError> {
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    check_name(name)?;
    Ok(name.to_owned())
}

/// The directory a generation of a collection is built in, beside its name; removed when it
/// is dropped, unless it was published.
#[derive(Debug)]
pub(crate) struct Staging {
    directory: PathBuf,
    published: bool,
}

impl Staging {
    pub(crate) fn create(target: &Path, name: &str, generation: &str) -> io::Result<Self> {
        let directory = target.with_file_name(format!(".{name}.{generation}"));
        fs::create_dir_all(&directory)?;
        Ok(Self {
            directory,
            published: false,
        })
    }

    pub(crate) fn path(&self) -> &Path {
        &self.directory
    }

    /// Makes the finished generation the collection at `target`, and removes the one it
    /// replaces.
    pub(crate) fn publish(mut self, target: &Path, name: &str) -> io::Result<()> {
        // The parent of a bare name is the empty path, which names no directory.
        let parent = match target.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        let previous = swap(&self.directory, target, name, parent)?;
        // The name points here now, so whatever fails after this, the files stay.
        self.published = true;
        // Make the rename itself durable, and not only the files it points at. Where that fails
        // the generation it replaced is left too: after a power cut the name may point at it
        // again, and a name pointing at nothing is worse than a directory nobody removes.
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        if let Some(previous) = previous {
            // Only a directory this module named is ever removed: a link the user pointed at
            // a directory of their own is replaced, and what it pointed at is left alone.
            let ours = previous
                .file_name()
                .and_then(|file| file.to_str())
                .is_some_and(|file| file.starts_with(&format!(".{name}.")));
            if ours && previous.parent() == Some(parent) && previous != self.directory {
                // Best effort: a directory left behind costs space, not correctness.
                let _ = fs::remove_dir_all(previous);
            }
        }
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

/// The directory the files of the collection at a path are read from: the generation the
/// name points at now.
pub(crate) fn resolve(target: &Path) -> Result<PathBuf, CollectionError> {
    fs::canonicalize(target).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => CollectionError::NotFound(target.to_owned()),
        _ => CollectionError::Io(error),
    })
}

#[cfg(unix)]
fn swap(staged: &Path, target: &Path, name: &str, parent: &Path) -> io::Result<Option<PathBuf>> {
    let generation = staged.file_name().unwrap_or_default();
    let link = parent.join(format!("{}.link", generation.to_string_lossy()));
    std::os::unix::fs::symlink(generation, &link)?;
    let previous = match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::read_link(target).ok().map(|to| parent.join(to))
        }
        // A directory standing where the link goes, copied in whole from elsewhere: a
        // rename cannot replace a directory with a link, so it is moved aside first.
        Ok(metadata) if metadata.is_dir() => {
            let aside = parent.join(format!(".{name}.replaced"));
            let _ = fs::remove_dir_all(&aside);
            fs::rename(target, &aside)?;
            Some(aside)
        }
        Ok(_) => {
            fs::remove_file(target)?;
            None
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    fs::rename(&link, target)?;
    Ok(previous)
}

#[cfg(not(unix))]
fn swap(staged: &Path, target: &Path, name: &str, parent: &Path) -> io::Result<Option<PathBuf>> {
    let previous = if target.exists() {
        let aside = parent.join(format!(".{name}.replaced"));
        let _ = fs::remove_dir_all(&aside);
        fs::rename(target, &aside)?;
        Some(aside)
    } else {
        None
    };
    fs::rename(staged, target)?;
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_names() {
        for name in ["osm.areas", "landuse.z9", "a_b", "0"] {
            assert!(check_name(name).is_ok(), "{name}");
        }
        for name in ["", ".hidden", "Upper", "with space", "a/b", "é"] {
            assert!(check_name(name).is_err(), "{name}");
        }
    }
}
