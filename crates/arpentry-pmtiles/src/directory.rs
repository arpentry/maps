//! The directories of an archive: what maps a tile id to its bytes.
//!
//! A directory is a sorted list of entries. A tile entry covers a run of consecutive tile
//! ids that share one blob; a leaf pointer covers every id from its own up to the next
//! entry's, and says where the directory that continues the search is. The root directory
//! is read when the archive is opened, and is kept small enough to arrive with the header
//! in one 16 KB request; whatever does not fit is spilled into leaves.

use crate::{Compression, Error, Result, TileId};

/// An entry of a directory.
///
/// One that a reader hands out always addresses tiles: the run of
/// [`run_length`](Self::run_length) consecutive ids from [`tile_id`](Self::tile_id) that
/// share one blob of [`length`](Self::length) bytes. Where that blob lies is the
/// reader's own business, and [`Reader::tile_data`](crate::Reader::tile_data) is how it
/// is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    tile_id: TileId,
    run_length: u64,
    offset: u64,
    length: u64,
}

impl Entry {
    pub(crate) fn tile(tile_id: TileId, offset: u64, length: u64) -> Self {
        Entry {
            tile_id,
            run_length: 1,
            offset,
            length,
        }
    }

    /// A pointer to the leaf directory at `offset` in the leaf section: a run length of
    /// zero is what marks it as one.
    fn leaf(tile_id: TileId, offset: u64, length: u64) -> Self {
        Entry {
            tile_id,
            run_length: 0,
            offset,
            length,
        }
    }

    /// The first tile id the entry covers.
    #[must_use]
    pub fn tile_id(&self) -> TileId {
        self.tile_id
    }

    /// How many consecutive tile ids share the blob.
    #[must_use]
    pub fn run_length(&self) -> u64 {
        self.run_length
    }

    /// The tile ids the entry covers, in order.
    pub fn tiles(&self) -> impl Iterator<Item = TileId> + '_ {
        (0..self.run_length).map_while(|k| TileId::new(self.tile_id.get() + k))
    }

    /// The length of the blob in bytes, as stored.
    #[must_use]
    pub fn length(&self) -> u64 {
        self.length
    }

    pub(crate) fn is_leaf(&self) -> bool {
        self.run_length == 0
    }

    pub(crate) fn offset(&self) -> u64 {
        self.offset
    }

    /// The id one past the last the entry covers.
    pub(crate) fn end(&self) -> u64 {
        // The run length is whatever the archive said, up to `u64::MAX`.
        self.tile_id.get().saturating_add(self.run_length)
    }

    /// Whether `next` continues this entry's run: the id that follows it, sharing its blob.
    pub(crate) fn extends_to(&self, next: &Entry) -> bool {
        next.tile_id.get() == self.end() && next.offset == self.offset && next.length == self.length
    }

    pub(crate) fn extend(&mut self, by: u64) {
        self.run_length += by;
    }
}

/// The entries of one root or one leaf, sorted by tile id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Directory {
    entries: Vec<Entry>,
}

impl Directory {
    pub(crate) fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entry covering a tile id, or `None` when the directory does not address it.
    ///
    /// The result is a tile entry or the leaf pointer that continues the search; the
    /// caller tells them apart by [`Entry::is_leaf`].
    pub(crate) fn find(&self, tile_id: TileId) -> Option<Entry> {
        let id = tile_id.get();
        // The last entry starting at or before the id is the only one that can cover it.
        let index = self
            .entries
            .partition_point(|entry| entry.tile_id.get() <= id);
        let entry = *self.entries.get(index.checked_sub(1)?)?;
        (entry.is_leaf() || id < entry.end()).then_some(entry)
    }

    /// Reads a directory from the bytes stored in an archive.
    pub(crate) fn from_bytes(bytes: &[u8], compression: Compression) -> Result<Self> {
        let entries = decode(&compression.decompress(bytes)?)?;
        Ok(Directory { entries })
    }
}

/// Serializes and compresses entries as a directory is stored in an archive.
pub(crate) fn to_bytes(entries: &[Entry], compression: Compression) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(entries.len() * 4 + 4);
    encode(entries, &mut out);
    compression.compress(&out)
}

/// Writes the entries as four columns of varints, so that neighbouring values of the same
/// field compress together.
fn encode(entries: &[Entry], out: &mut Vec<u8>) {
    varint(out, entries.len() as u64);

    // Tile ids ascend, so only the gap to the previous entry is stored.
    let mut last = 0;
    for entry in entries {
        varint(out, entry.tile_id.get() - last);
        last = entry.tile_id.get();
    }
    for entry in entries {
        varint(out, entry.run_length);
    }
    for entry in entries {
        varint(out, entry.length);
    }

    // An offset that continues the previous blob is stored as 0; every other offset is
    // shifted by one so that 0 stays free to act as that marker.
    let mut previous: Option<&Entry> = None;
    for entry in entries {
        match previous {
            Some(p) if p.offset.checked_add(p.length) == Some(entry.offset) => varint(out, 0),
            _ => varint(out, entry.offset + 1),
        }
        previous = Some(entry);
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<Entry>> {
    let mut input = Varints(bytes);
    let count = input.next()?;
    // Every entry takes at least four bytes, which bounds what a corrupt count can ask for.
    let count = usize::try_from(count)
        .ok()
        .filter(|&count| count <= bytes.len() / 4)
        .ok_or_else(|| Error::malformed("directory entry count exceeds its bytes"))?;

    let mut entries = Vec::with_capacity(count);
    let mut last = 0u64;
    for _ in 0..count {
        last = last
            .checked_add(input.next()?)
            .filter(|&id| id < TileId::COUNT)
            .ok_or_else(|| Error::malformed("tile id beyond the last zoom level"))?;
        entries.push(Entry::leaf(TileId::unchecked(last), 0, 0));
    }
    for entry in &mut entries {
        entry.run_length = input.next()?;
    }
    for entry in &mut entries {
        entry.length = input.next()?;
    }
    let mut previous: Option<Entry> = None;
    for entry in &mut entries {
        entry.offset = match (input.next()?, previous) {
            (0, Some(p)) => p
                .offset
                .checked_add(p.length)
                .ok_or_else(|| Error::malformed("directory offset overflows"))?,
            (0, None) => return Err(Error::malformed("first directory offset is missing")),
            (value, _) => value - 1,
        };
        previous = Some(*entry);
    }
    Ok(entries)
}

/// The serialized root and leaf sections of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Directories {
    /// The bytes of the root directory.
    pub(crate) root: Vec<u8>,
    /// The bytes of the concatenated leaf directories, empty when the root holds every
    /// entry.
    pub(crate) leaves: Vec<u8>,
}

/// The entries of a leaf, unless the root would not fit: compressed, a few bytes each, they
/// come to about what the root may be, so that reaching a tile through a leaf is one more
/// request of the same size.
const LEAF_ENTRIES: usize = 5000;

impl Directories {
    /// Arranges entries into a root directory that fits within a byte budget, spilling
    /// into leaf directories when it does not.
    ///
    /// A root that fits one range request is what lets a reader open a remote archive
    /// without downloading it, so the budget is the constraint the layout is solved for.
    /// What the pointers of a root take is measured, and the leaves made longer by as much
    /// as it is over; once a single leaf holds every entry the root is one pointer, which
    /// fits any budget a real archive uses.
    pub(crate) fn build(
        entries: &[Entry],
        root_budget: usize,
        compression: Compression,
    ) -> Result<Self> {
        // An entry rarely compresses to less than a byte, so more of them than the budget has
        // bytes are not worth compressing to find out.
        if entries.len() <= root_budget {
            let root = to_bytes(entries, compression)?;
            if root.len() <= root_budget {
                return Ok(Directories {
                    root,
                    leaves: Vec::new(),
                });
            }
        }
        let mut leaf_size = LEAF_ENTRIES;
        loop {
            let directories = Directories::split(entries, leaf_size, compression)?;
            let size = directories.root.len();
            if size <= root_budget || leaf_size >= entries.len() {
                return Ok(directories);
            }
            // Fewer pointers compress a little worse each, which the last sixteenth is for.
            leaf_size = (leaf_size * size).div_ceil(root_budget - root_budget / 16);
        }
    }

    /// Splits the entries into leaves of at most `leaf_size` entries and a root pointing
    /// to them.
    fn split(entries: &[Entry], leaf_size: usize, compression: Compression) -> Result<Self> {
        let mut root = Vec::with_capacity(entries.len().div_ceil(leaf_size));
        let mut leaves = Vec::new();
        let mut raw = Vec::new();
        for chunk in entries.chunks(leaf_size) {
            raw.clear();
            encode(chunk, &mut raw);
            let leaf = compression.compress(&raw)?;
            root.push(Entry::leaf(
                chunk[0].tile_id,
                leaves.len() as u64,
                leaf.len() as u64,
            ));
            leaves.extend_from_slice(&leaf);
        }
        Ok(Directories {
            root: to_bytes(&root, compression)?,
            leaves,
        })
    }
}

fn varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        #[expect(clippy::cast_possible_truncation, reason = "masked to seven bits")]
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    #[expect(clippy::cast_possible_truncation, reason = "below 0x80")]
    out.push(value as u8);
}

/// The LEB128 integers of a directory, read in order.
struct Varints<'a>(&'a [u8]);

impl Varints<'_> {
    /// The largest number of bytes a 64-bit value can occupy: ceil(64 / 7).
    const MAX_BYTES: usize = 10;

    fn next(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for (i, &byte) in self.0.iter().take(Self::MAX_BYTES).enumerate() {
            let shift = 7 * i;
            let payload = u64::from(byte & 0x7f);
            if shift + 7 > 64 && payload >> (64 - shift) != 0 {
                return Err(Error::malformed("varint exceeds 64 bits"));
            }
            value |= payload << shift;
            if byte < 0x80 {
                self.0 = &self.0[i + 1..];
                return Ok(value);
            }
        }
        Err(Error::malformed("truncated varint"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(tile_id: u64, offset: u64, length: u64, run_length: u64) -> Entry {
        Entry {
            tile_id: TileId::new(tile_id).unwrap(),
            run_length,
            offset,
            length,
        }
    }

    fn directory(entries: Vec<Entry>) -> Directory {
        Directory { entries }
    }

    fn id(id: u64) -> TileId {
        TileId::new(id).unwrap()
    }

    #[test]
    fn finds_nothing_in_an_empty_directory() {
        assert_eq!(directory(vec![]).find(id(0)), None);
    }

    /// A tile, a run of four, a gap, and a tile that shares its contents with the first.
    #[test]
    fn finds_the_entry_that_holds_an_id() {
        let (first, run, last) = (entry(7, 0, 40, 1), entry(8, 40, 9, 4), entry(21, 0, 40, 1));
        let d = directory(vec![first, run, last]);
        for (held, by) in [(7, first), (8, run), (11, run), (21, last)] {
            assert_eq!(d.find(id(held)), Some(by), "{held}");
        }
        for missing in [0, 6, 12, 20, 22] {
            assert_eq!(d.find(id(missing)), None, "{missing}");
        }
    }

    #[test]
    fn a_leaf_pointer_covers_everything_up_to_the_next_entry() {
        let (low, high) = (entry(3, 0, 64, 0), entry(40, 64, 80, 0));
        let d = directory(vec![low, high]);
        for (held, by) in [(3, low), (39, low), (40, high), (9_999, high)] {
            assert_eq!(d.find(id(held)), Some(by), "{held}");
        }
        assert_eq!(d.find(id(2)), None);
    }

    #[test]
    fn round_trips_entries() {
        let entries = vec![
            entry(0, 0, 10, 1),
            entry(1, 10, 20, 1),
            entry(2, 30, 5, 3),
            entry(100, 500, 7, 1),
            entry(101, 0, 10, 1),
        ];
        for compression in [Compression::None, Compression::Gzip] {
            let bytes = to_bytes(&entries, compression).unwrap();
            let read = Directory::from_bytes(&bytes, compression).unwrap();
            assert_eq!(read.entries(), entries);
        }
    }

    #[test]
    fn round_trips_an_empty_directory() {
        let bytes = to_bytes(&[], Compression::None).unwrap();
        assert_eq!(bytes, [0]);
        assert!(
            Directory::from_bytes(&bytes, Compression::None)
                .unwrap()
                .entries()
                .is_empty()
        );
    }

    #[test]
    fn round_trips_large_values() {
        let entries = vec![entry(TileId::COUNT - 1, u64::MAX - 1, 1, u64::MAX)];
        let bytes = to_bytes(&entries, Compression::None).unwrap();
        let read = Directory::from_bytes(&bytes, Compression::None).unwrap();
        assert_eq!(read.entries(), entries);
    }

    /// A run is as long as the archive says, and an archive may say anything.
    #[test]
    fn finds_within_a_run_longer_than_the_ids() {
        let d = directory(vec![entry(100, 1, 1, u64::MAX)]);
        assert_eq!(d.find(id(101)), Some(entry(100, 1, 1, u64::MAX)));
    }

    #[test]
    fn rejects_truncated_directories() {
        let bytes = to_bytes(&[entry(5, 0, 10, 1)], Compression::None).unwrap();
        let error =
            Directory::from_bytes(&bytes[..bytes.len() - 1], Compression::None).unwrap_err();
        assert!(matches!(error, Error::Malformed { .. }), "{error}");
    }

    #[test]
    fn rejects_counts_the_bytes_cannot_hold() {
        let mut bytes = Vec::new();
        varint(&mut bytes, 1 << 40);
        let error = Directory::from_bytes(&bytes, Compression::None).unwrap_err();
        assert!(matches!(error, Error::Malformed { .. }), "{error}");
    }

    #[test]
    fn rejects_ids_beyond_the_last_zoom() {
        let mut bytes = Vec::new();
        varint(&mut bytes, 1);
        varint(&mut bytes, TileId::COUNT);
        bytes.extend([1, 1, 1]);
        let error = Directory::from_bytes(&bytes, Compression::None).unwrap_err();
        assert!(matches!(error, Error::Malformed { .. }), "{error}");
    }

    #[test]
    fn rejects_varints_wider_than_a_word() {
        let mut input = Varints(&[0xff; 10]);
        assert!(input.next().is_err());
        let mut input = Varints(&[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01]);
        assert_eq!(input.next().unwrap(), 1 << 63);
    }

    #[test]
    fn keeps_everything_in_the_root_when_it_fits() {
        let entries = vec![entry(0, 0, 100, 1)];
        let directories = Directories::build(&entries, 100, Compression::None).unwrap();
        assert!(directories.leaves.is_empty());
        let root = Directory::from_bytes(&directories.root, Compression::None).unwrap();
        assert_eq!(root.entries(), entries);
    }

    #[test]
    fn spills_into_leaves_when_the_root_does_not_fit() {
        // Lengths that vary keep the directory from compressing to nothing.
        let mut offset = 0;
        let entries: Vec<Entry> = (0..1000)
            .map(|i| {
                let length = (i * 7919) % 1_000_000;
                let e = entry(i, offset, length, 1);
                offset += length;
                e
            })
            .collect();

        let directories = Directories::build(&entries, 1024, Compression::None).unwrap();
        assert!(directories.root.len() <= 1024);
        assert!(!directories.leaves.is_empty());

        // Every root entry points to a leaf, and the leaves hold the entries in order.
        let root = Directory::from_bytes(&directories.root, Compression::None).unwrap();
        let mut collected = Vec::new();
        for pointer in root.entries() {
            assert!(pointer.is_leaf());
            let start = usize::try_from(pointer.offset()).unwrap();
            let end = start + usize::try_from(pointer.length()).unwrap();
            let leaf =
                Directory::from_bytes(&directories.leaves[start..end], Compression::None).unwrap();
            collected.extend_from_slice(leaf.entries());
        }
        assert_eq!(collected, entries);
    }
}
