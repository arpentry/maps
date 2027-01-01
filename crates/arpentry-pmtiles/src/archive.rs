//! The structure of an open archive, with no I/O of its own.
//!
//! Finding a tile is a walk: the root directory names a tile entry or a leaf, a leaf
//! names another, until an entry addresses bytes. Only the reads in between differ
//! between a source that blocks and one that is awaited, so the walk lives here once and
//! [`Reader`](crate::Reader) and [`AsyncReader`](crate::AsyncReader) each drive it with
//! the reads of their kind.

use std::sync::{Arc, PoisonError, RwLock};

use crate::directory::Directory;
use crate::header::{self, Layout, Section};
use crate::{Entry, Error, Header, Result, TileId};

/// The header and, in nearly every archive, the whole root directory lie in the first
/// 16 KB, so one request of that size opens the archive.
pub(crate) const INITIAL_READ: usize = 16384;

/// Leaf directories may point to further leaf directories. Archives in practice nest one
/// level deep; the bound only stops a corrupt archive from looping forever.
pub(crate) const MAX_DIRECTORY_DEPTH: usize = 4;

/// How many leaf directories are kept.
///
/// A tile is found by reading a directory and then the tile, so a reader that keeps no
/// directories doubles the reads it makes. Against a file that is a page already in
/// memory; against a remote source it is a second round trip for every tile. Tiles are
/// addressed along a curve that keeps neighbours together, so the few directories
/// covering the region being looked at are asked for over and over, and a small number
/// of them is enough.
const CACHED_LEAVES: usize = 64;

/// An archive's header, layout and directories.
#[derive(Debug)]
pub(crate) struct Archive {
    header: Header,
    layout: Layout,
    root: Arc<Directory>,
    leaves: RwLock<LeafCache>,
}

/// The most a reader allocates ahead of what the source has made good on.
///
/// The length of a section or of a tile is what the archive claims, and a corrupt one can
/// claim more than there is memory. A longer range is read in pieces of this size, so that
/// it fails where the source ends. No tile or directory comes near it, so each is still a
/// single read.
pub(crate) const MAX_PIECE: usize = 16 << 20;

/// What opening an archive from its first bytes yields: the header and layout, and the
/// root directory when those bytes held it.
pub(crate) struct Opening<'a> {
    pub(crate) header: Header,
    pub(crate) layout: Layout,
    /// Where the root directory lies, for when `root` is `None`.
    pub(crate) root_range: Range,
    pub(crate) root: Option<&'a [u8]>,
}

impl Archive {
    /// Decodes the header from the first bytes of an archive and finds the root
    /// directory among them, if the bytes reach that far.
    pub(crate) fn open(head: &[u8]) -> Result<Opening<'_>> {
        let (header, layout) = header::decode(head)?;
        let root_range = locate(layout.root, 0, layout.root.length)?;
        let root = usize::try_from(root_range.offset)
            .ok()
            .and_then(|start| head.get(start..)?.get(..root_range.length));
        Ok(Opening {
            header,
            layout,
            root_range,
            root,
        })
    }

    pub(crate) fn new(header: Header, layout: Layout, root: &[u8]) -> Result<Self> {
        let root = Directory::from_bytes(root, header.internal_compression)?;
        Ok(Archive {
            header,
            layout,
            root: Arc::new(root),
            leaves: RwLock::new(LeafCache::default()),
        })
    }

    pub(crate) fn header(&self) -> &Header {
        &self.header
    }

    pub(crate) fn root(&self) -> &Arc<Directory> {
        &self.root
    }

    /// The metadata section, whole.
    pub(crate) fn metadata(&self) -> Result<Range> {
        let section = self.layout.metadata;
        locate(section, 0, section.length)
    }

    /// The bytes a tile entry addresses.
    pub(crate) fn tile_data(&self, entry: &Entry) -> Result<Range> {
        locate(self.layout.tiles, entry.offset(), entry.length())
    }

    /// The bytes of the leaf a pointer names.
    pub(crate) fn leaf(&self, pointer: &Entry) -> Result<Range> {
        locate(self.layout.leaves, pointer.offset(), pointer.length())
    }

    /// Walks the directories in hand towards a tile id, from the root or from where a
    /// previous step left off.
    ///
    /// Returns the tile entry, or `None` when the archive does not address the id, as
    /// soon as the directories already read decide it; otherwise the pointer to the leaf
    /// that must be read next, which the driver hands back through [`enter`](Self::enter).
    pub(crate) fn walk(&self, tile_id: TileId, at: &mut Walk) -> Result<Step> {
        loop {
            let directory = at.leaf.as_deref().unwrap_or(&self.root);
            let Some(entry) = directory.find(tile_id) else {
                return Ok(Step::Found(None));
            };
            if !entry.is_leaf() {
                return Ok(Step::Found(Some(entry)));
            }
            if at.depth == MAX_DIRECTORY_DEPTH {
                return Err(Error::malformed(format!(
                    "leaf directories nested more than {MAX_DIRECTORY_DEPTH} deep"
                )));
            }
            at.depth += 1;
            match self.cached_leaf(entry.offset()) {
                Some(leaf) => at.leaf = Some(leaf),
                None => return Ok(Step::Fetch(entry)),
            }
        }
    }

    /// Continues a walk into a leaf whose bytes the driver has read.
    pub(crate) fn enter(&self, at: &mut Walk, pointer: &Entry, bytes: &[u8]) -> Result<()> {
        at.leaf = Some(self.decode_leaf(pointer, bytes)?);
        Ok(())
    }

    /// A leaf directory already read and kept. An offset identifies a directory on its
    /// own: each is written once.
    ///
    /// Finding one only reads the cache, so the threads of an export, each walking to its
    /// own tiles through the same few leaves, do not queue for one another. A leaf is
    /// marked as used again only when it has drifted among the older half, where it would
    /// soon be let go.
    pub(crate) fn cached_leaf(&self, offset: u64) -> Option<Arc<Directory>> {
        let leaves = self.leaves.read().unwrap_or_else(PoisonError::into_inner);
        let (directory, ageing) = leaves.find(offset)?;
        drop(leaves);
        if ageing {
            self.leaves
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .renew(offset);
        }
        Some(directory)
    }

    /// Decodes a leaf from its bytes and keeps it, since the tiles around a tile are
    /// addressed through it.
    pub(crate) fn decode_leaf(&self, pointer: &Entry, bytes: &[u8]) -> Result<Arc<Directory>> {
        let directory = Arc::new(Directory::from_bytes(
            bytes,
            self.header.internal_compression,
        )?);
        self.leaves
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(pointer.offset(), Arc::clone(&directory));
        Ok(directory)
    }
}

/// Where `length` bytes at `offset` within a section lie in the archive, refusing a range
/// that leaves the section: an entry that points outside it is corrupt, not a longer read.
/// A section that runs past the last offset a file can have is corrupt too, so the end of a
/// range never overflows.
fn locate(section: Section, offset: u64, length: u64) -> Result<Range> {
    let inside = offset
        .checked_add(length)
        .is_some_and(|end| end <= section.length);
    if !inside {
        return Err(Error::malformed("entry points outside its section"));
    }
    if section.offset.checked_add(section.length).is_none() {
        return Err(Error::malformed("section runs past the end of any file"));
    }
    let length = usize::try_from(length)
        .map_err(|_| Error::malformed("length exceeds addressable memory"))?;
    Ok(Range {
        offset: section.offset + offset,
        length,
    })
}

/// A read the driver must make: `length` bytes at `offset` in the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) offset: u64,
    pub(crate) length: usize,
}

/// Where a walk towards a tile has got to.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    leaf: Option<Arc<Directory>>,
    depth: usize,
}

/// What a step of a walk decided.
#[derive(Debug)]
pub(crate) enum Step {
    /// The directories in hand settle it.
    Found(Option<Entry>),
    /// The leaf this pointer names must be read before the walk can go on.
    Fetch(Entry),
}

/// The most recently used leaves, most recent last, nearly.
///
/// A leaf found among the newer half stays where it is, which makes finding it a read; only
/// one found among the older half is moved to the end. So the order is that of use to
/// within half the cache, and a leaf in use is never the one let go.
///
/// A scan of a few dozen entries costs less than the lock around it, so there is no
/// index to keep in step.
#[derive(Debug, Default)]
struct LeafCache {
    leaves: Vec<(u64, Arc<Directory>)>,
}

impl LeafCache {
    /// A leaf, and whether it lies among the older half and should be renewed.
    fn find(&self, offset: u64) -> Option<(Arc<Directory>, bool)> {
        let index = self.leaves.iter().position(|(o, _)| *o == offset)?;
        Some((Arc::clone(&self.leaves[index].1), index < CACHED_LEAVES / 2))
    }

    /// Makes a leaf the most recently used, if it is still held.
    fn renew(&mut self, offset: u64) {
        if let Some(index) = self.leaves.iter().position(|(o, _)| *o == offset) {
            let leaf = self.leaves.remove(index);
            self.leaves.push(leaf);
        }
    }

    fn insert(&mut self, offset: u64, directory: Arc<Directory>) {
        // Two tasks that missed the same leaf both arrive here; one copy is enough.
        if self.leaves.iter().any(|(o, _)| *o == offset) {
            return;
        }
        if self.leaves.len() == CACHED_LEAVES {
            self.leaves.remove(0);
        }
        self.leaves.push((offset, directory));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Compression;

    fn leaf() -> Arc<Directory> {
        let bytes = crate::directory::to_bytes(&[], Compression::None).unwrap();
        Arc::new(Directory::from_bytes(&bytes, Compression::None).unwrap())
    }

    fn held(cache: &LeafCache) -> Vec<u64> {
        cache.leaves.iter().map(|(offset, _)| *offset).collect()
    }

    #[test]
    fn a_leaf_in_use_is_kept_and_the_one_unused_longest_is_let_go() {
        let mut cache = LeafCache::default();
        let count = CACHED_LEAVES as u64;
        for offset in 0..count {
            cache.insert(offset, leaf());
        }

        // Among the newer half, found where it is; among the older, to be renewed.
        assert!(matches!(cache.find(count - 1), Some((_, false))));
        assert!(matches!(cache.find(0), Some((_, true))));
        cache.renew(0);
        assert_eq!(held(&cache).last(), Some(&0));

        // The next leaf pushes out the oldest left, which is no longer the one renewed.
        cache.insert(count, leaf());
        assert!(cache.find(0).is_some());
        assert!(cache.find(1).is_none());
        assert_eq!(held(&cache).len(), CACHED_LEAVES);

        // One already held is not held twice.
        cache.insert(count, leaf());
        assert_eq!(held(&cache).len(), CACHED_LEAVES);
        assert!(cache.find(count + 1).is_none());
    }
}
