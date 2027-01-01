//! An R-tree built once, packed into one array, and read in place.

use std::io::{self, Write};
use std::ops::{Deref, Range};

use bytemuck::{Pod, Zeroable};

/// Entries per node.
///
/// Sixteen, as in Flatbush, which packs a tree bottom-up into an array as this does: a node is
/// a few cache lines scanned linearly, and a tree over a hundred million entries is seven
/// levels deep.
const NODE: usize = 16;

/// What the bytes of a tree begin with, so that a file of something else is refused rather
/// than searched: the magic, the version of the layout, and the number of leaves.
const MAGIC: [u8; 4] = *b"BMPR";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 16;
const ENTRY_BYTES: usize = size_of::<Entry>();

/// What a packed tree holds per item: a rectangle on an integer grid, and a range of levels.
///
/// The rectangle is inclusive on both sides, and its coordinates are integers because the
/// tree compares them exactly: a caller with real coordinates fixes a grid, and the question
/// "does this rectangle meet that one" then has one answer, not one per rounding.
///
/// The levels are a third axis a search can be narrowed by, as the half-open range
/// `levels[0]..levels[1]`: what a level means is the caller's business. A tree over map
/// features uses it for the zooms a feature is drawn at, which lets a search at one zoom
/// skip a whole subtree of features drawn only at others without reading any of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Entry {
    /// The lower corner.
    pub min: [i32; 2],
    /// The upper corner, inclusive.
    pub max: [i32; 2],
    /// The first level, and the first level beyond.
    pub levels: [u8; 2],
    padding: [u8; 2],
}

impl Entry {
    /// An entry from its corners and its levels.
    #[must_use]
    pub fn new(min: [i32; 2], max: [i32; 2], levels: Range<u8>) -> Self {
        Self {
            min,
            max,
            levels: [levels.start, levels.end],
            padding: [0; 2],
        }
    }

    /// Whether the two share a point of the grid and a level. Touching counts; an empty
    /// range of levels meets nothing.
    #[must_use]
    pub fn meets(&self, other: &Entry) -> bool {
        self.min[0] <= other.max[0]
            && self.max[0] >= other.min[0]
            && self.min[1] <= other.max[1]
            && self.max[1] >= other.min[1]
            && self.levels[0].max(other.levels[0]) < self.levels[1].min(other.levels[1])
    }

    /// The smallest entry covering both, which is what a node of the tree holds.
    fn cover(self, other: Entry) -> Entry {
        Entry {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])],
            levels: [
                self.levels[0].min(other.levels[0]),
                self.levels[1].max(other.levels[1]),
            ],
            padding: [0; 2],
        }
    }
}

/// Writes a packed tree over leaves, in the order given.
///
/// The order is the caller's, and it is the whole of what makes the tree good: each node
/// covers sixteen consecutive leaves, so leaves that are consecutive should be neighbours.
/// Sorting by [`hilbert`](crate::hilbert()) of the centre is the usual way to get there. The
/// order is also kept: a search answers with the position of a leaf in it, so a caller that
/// wrote its records in the same order can find a record by that position alone.
///
/// Leaves are streamed to `out` as they come; only the level above them is held, which is
/// a sixteenth of their size.
///
/// # Errors
///
/// Fails if `out` does, or if the iterator yields a number of leaves other than it said.
pub fn pack<W: Write>(leaves: impl ExactSizeIterator<Item = Entry>, mut out: W) -> io::Result<()> {
    let count = leaves.len();
    out.write_all(&MAGIC)?;
    out.write_all(&VERSION.to_le_bytes())?;
    out.write_all(&(count as u64).to_le_bytes())?;

    let mut written = 0usize;
    let mut level: Vec<Entry> = Vec::with_capacity(count.div_ceil(NODE));
    for leaf in leaves {
        out.write_all(bytemuck::bytes_of(&leaf))?;
        if written.is_multiple_of(NODE) {
            level.push(leaf);
        } else if let Some(node) = level.last_mut() {
            *node = node.cover(leaf);
        }
        written += 1;
    }
    if written != count {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{count} leaves were announced and {written} given"),
        ));
    }

    // A single leaf is its own root, and so is a single node: nothing is written above it.
    if count > 1 {
        loop {
            out.write_all(bytemuck::cast_slice(&level))?;
            if level.len() == 1 {
                break;
            }
            level = level
                .chunks(NODE)
                .map(|children| {
                    children[1..]
                        .iter()
                        .fold(children[0], |node, child| node.cover(*child))
                })
                .collect();
        }
    }
    out.flush()
}

/// A packed R-tree, read in place from the bytes [`pack`] wrote.
///
/// Where [`RTree`](crate::RTree) is built by inserting and lives in memory, this one is
/// built once, in one pass, and never changed. That buys a layout with no pointers at all:
/// the leaves are stored in the order they were given, each level above them after the one
/// below, and the children of node `i` are the entries `16 i .. 16 i + 16` of the level
/// beneath. The bytes are the tree, so a file of them is searched by mapping it, with
/// nothing to rebuild or deserialise.
///
/// The bytes can be anything that dereferences to a slice: a mapped file, or a vector in a
/// test. They need no alignment; an entry is copied out when it is read.
///
/// ```
/// use arpentry_index::{Entry, PackedRTree, pack};
///
/// let leaves = [
///     Entry::new([0, 0], [10, 10], 0..20),
///     Entry::new([20, 20], [30, 30], 12..20),
/// ];
/// let mut bytes = Vec::new();
/// pack(leaves.into_iter(), &mut bytes)?;
///
/// let tree = PackedRTree::new(bytes).expect("the bytes pack wrote");
/// let found: Vec<usize> = tree.search(Entry::new([5, 5], [25, 25], 14..15)).collect();
/// assert_eq!(found, [0, 1]);
/// let found: Vec<usize> = tree.search(Entry::new([5, 5], [25, 25], 8..9)).collect();
/// assert_eq!(found, [0], "the second is not at level 8");
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct PackedRTree<B> {
    bytes: B,
    leaves: usize,
    /// The index of the first entry of each level, leaves first, and one past the last.
    starts: Vec<usize>,
}

impl<B: Deref<Target = [u8]>> PackedRTree<B> {
    /// Reads a tree from its bytes, or `None` when they are not the bytes of one: another
    /// format, another version, or a tree cut short.
    pub fn new(bytes: B) -> Option<Self> {
        let header = bytes.get(..HEADER_BYTES)?;
        if header[..4] != MAGIC || header[4..8] != VERSION.to_le_bytes() {
            return None;
        }
        let leaves = usize::try_from(u64::from_le_bytes(header[8..16].try_into().ok()?)).ok()?;
        // Checked before the levels are laid out, so that a count no file could hold is
        // refused rather than summed.
        if leaves > bytes.len() / ENTRY_BYTES {
            return None;
        }
        let starts = starts(leaves);
        let total = starts[starts.len() - 1];
        if bytes.len() != HEADER_BYTES + total * ENTRY_BYTES {
            return None;
        }
        Some(Self {
            bytes,
            leaves,
            starts,
        })
    }

    /// The number of leaves.
    #[must_use]
    pub fn len(&self) -> usize {
        self.leaves
    }

    /// Whether the tree holds no leaves.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.leaves == 0
    }

    /// The leaf at a position, or `None` past the end.
    #[must_use]
    pub fn get(&self, leaf: usize) -> Option<Entry> {
        (leaf < self.leaves).then(|| self.entry(leaf))
    }

    /// The positions of the leaves that meet the query, in increasing order.
    ///
    /// Nothing is collected: the walk keeps a stack of the nodes it has yet to visit, so a
    /// caller that stops early pays for what it took. Increasing order is what lets a caller
    /// whose records are laid out in leaf order read them front to back.
    #[must_use]
    pub fn search(&self, query: Entry) -> Search<'_, B> {
        let mut stack = Vec::with_capacity(NODE * self.starts.len());
        let top = self.starts.len().saturating_sub(2);
        if !self.is_empty() && self.entry(self.starts[top]).meets(&query) {
            stack.push((top, 0));
        }
        Search {
            tree: self,
            query,
            stack,
        }
    }

    /// The entry at an index of the whole array. Copied out, because the bytes carry no
    /// alignment.
    fn entry(&self, index: usize) -> Entry {
        let start = HEADER_BYTES + index * ENTRY_BYTES;
        bytemuck::pod_read_unaligned(&self.bytes[start..start + ENTRY_BYTES])
    }
}

impl<B> std::fmt::Debug for PackedRTree<B> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PackedRTree")
            .field("leaves", &self.leaves)
            .field("levels", &self.starts.len().saturating_sub(1))
            .finish_non_exhaustive()
    }
}

/// Where each level of a tree over `leaves` starts, leaves first, followed by the total.
fn starts(leaves: usize) -> Vec<usize> {
    let mut starts = vec![0];
    let mut size = leaves;
    while size > 0 {
        starts.push(starts.last().expect("never empty") + size);
        if size == 1 {
            break;
        }
        size = size.div_ceil(NODE);
    }
    starts
}

/// The leaves of a [`PackedRTree`] that meet a query, by position, in increasing order.
#[derive(Debug)]
pub struct Search<'t, B> {
    tree: &'t PackedRTree<B>,
    query: Entry,
    /// Nodes that meet the query and are still to be visited, as a level and a position
    /// within it. Children are pushed last to first, so they come off first to last.
    stack: Vec<(usize, usize)>,
}

impl<B: Deref<Target = [u8]>> Iterator for Search<'_, B> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        loop {
            let (level, position) = self.stack.pop()?;
            if level == 0 {
                return Some(position);
            }
            let below = level - 1;
            let size = self.tree.starts[below + 1] - self.tree.starts[below];
            let first = position * NODE;
            for child in (first..(first + NODE).min(size)).rev() {
                if self
                    .tree
                    .entry(self.tree.starts[below] + child)
                    .meets(&self.query)
                {
                    self.stack.push((below, child));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(leaves: &[Entry]) -> PackedRTree<Vec<u8>> {
        let mut bytes = Vec::new();
        pack(leaves.iter().copied(), &mut bytes).unwrap();
        PackedRTree::new(bytes).unwrap()
    }

    /// A pseudo-random walk, so that the test needs no dependency and is the same each run.
    fn scatter(count: usize) -> Vec<Entry> {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        (0..count)
            .map(|_| {
                let (x, y) = ((next() % 1_000_000) as i32, (next() % 1_000_000) as i32);
                let from = (next() % 20) as u8;
                let size = (next() % 5000) as i32;
                Entry::new([x, y], [x + size, y + size], from..from + 3)
            })
            .collect()
    }

    #[test]
    fn finds_exactly_what_a_scan_finds() {
        for count in [0, 1, 2, 15, 16, 17, 255, 256, 257, 5000] {
            let leaves = scatter(count);
            let tree = packed(&leaves);
            assert_eq!(tree.len(), count);
            for query in scatter(50) {
                let found: Vec<usize> = tree.search(query).collect();
                let scanned: Vec<usize> = (0..count).filter(|&i| leaves[i].meets(&query)).collect();
                assert_eq!(found, scanned, "{count} leaves");
            }
        }
    }

    #[test]
    fn touching_counts_and_levels_are_half_open() {
        let tree = packed(&[Entry::new([0, 0], [10, 10], 5..8)]);
        let hits = |query| tree.search(query).count();
        assert_eq!(
            hits(Entry::new([10, 10], [20, 20], 5..6)),
            1,
            "a shared corner"
        );
        assert_eq!(hits(Entry::new([11, 0], [20, 20], 5..6)), 0);
        assert_eq!(
            hits(Entry::new([0, 0], [1, 1], 8..9)),
            0,
            "level 8 is past the end"
        );
        assert_eq!(hits(Entry::new([0, 0], [1, 1], 4..5)), 0);
        assert_eq!(hits(Entry::new([0, 0], [1, 1], 0..255)), 1);
    }

    #[test]
    fn refuses_bytes_that_are_not_a_tree() {
        let mut bytes = Vec::new();
        pack(scatter(100).into_iter(), &mut bytes).unwrap();
        assert!(PackedRTree::new(bytes[..bytes.len() - 1].to_vec()).is_none());
        assert!(PackedRTree::new(b"not a tree at all, no".to_vec()).is_none());
        assert!(PackedRTree::new(Vec::new()).is_none());
    }

    #[test]
    fn an_empty_range_of_levels_meets_nothing() {
        let everything = Entry::new([0, 0], [10, 10], 0..255);
        let nowhere = Entry::new([0, 0], [10, 10], 5..5);
        assert!(!everything.meets(&nowhere) && !nowhere.meets(&everything));
        assert_eq!(packed(&[nowhere]).search(everything).count(), 0);
    }

    #[test]
    fn keeps_the_leaves_in_the_order_given() {
        let leaves = scatter(40);
        let tree = packed(&leaves);
        for (position, leaf) in leaves.iter().enumerate() {
            assert_eq!(tree.get(position), Some(*leaf));
        }
        assert_eq!(tree.get(40), None);
    }
}
