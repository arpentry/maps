//! A map for keys that crowd the space they are drawn from.
//!
//! Ported from `DenseDataMap.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::fs;
use std::io;
use std::marker::PhantomData;
use std::path::Path;

use bytemuck::Pod;

use crate::map::Map;
use crate::memory::{FILE_SEGMENT_BYTES, HEAP_SEGMENT_BYTES, Memory, Slots};

/// Keys per page, as a power of two.
///
/// A page is the unit that is allocated on first write, so it sets what a key costs when it
/// stands alone: a thousand keys' worth of slots. Larger pages waste more on a lone key and
/// less on the table that finds them; a thousand keeps the table under a gigabyte for a
/// planet while a lone key costs a few kilobytes.
const PAGE_SHIFT: u32 = 10;
const KEYS_PER_PAGE: u64 = 1 << PAGE_SHIFT;
const SLOT_MASK: u64 = KEYS_PER_PAGE - 1;
const PRESENCE_BYTES_PER_PAGE: u64 = KEYS_PER_PAGE / 8;

const PAGES_OFFSET: usize = 0;
const LEN_OFFSET: usize = 8;
const PAGE_SHIFT_OFFSET: usize = 16;
const VALUE_BYTES_OFFSET: usize = 24;

/// A map from `u64` keys to fixed-size values, for keys that fill most of their range.
///
/// This is the map for the identifiers of an OpenStreetMap file: they run from one to some
/// maximum with most of the values in between taken, which is the case a hash map serves
/// worst and a flat array serves best. It is a flat array of the key space, cut into pages
/// so that a range of keys nobody uses costs nothing.
///
/// A lookup is three dependent reads and no search, whatever the size of the map: the page
/// table says where the key's page is, a bitmap of one bit per slot says whether the key was
/// ever written, and the page itself holds the value. The bitmap is what lets a value of all
/// zeroes be told from a key that was never there, so `get` can answer `None` honestly
/// without reserving a value to mean absent.
///
/// A key costs the value plus one bit, plus the slots left empty in the pages that were
/// touched. Keys spread thin waste a page each, and belong in a [`crate::SparseMap`].
///
/// # Example
///
/// ```
/// # use arpentry_store::{DenseMap, Map};
/// let mut coordinates = DenseMap::anonymous();
/// coordinates.insert(1_000_000, [6.63f64, 46.52])?;
///
/// assert_eq!(coordinates.get(1_000_000), Some([6.63, 46.52]));
/// assert_eq!(coordinates.get(1_000_001), None);
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct DenseMap<V: Pod> {
    /// Page number to the ordinal of its page, one greater, so that zero is "no page yet".
    table: Memory,
    /// One bit per slot: whether that key has been written.
    presence: Memory,
    /// The values, a page at a time.
    pages: Memory,
    /// Where a page's values start. The table and the bitmap need no such help: their
    /// widths are eight bytes and one bit per key, fixed by the map and both powers of two,
    /// so they divide any segment and are found by multiplying. Only a page of values takes
    /// its width from `V`, and so only it can leave a tail at the end of a segment.
    page_slots: Slots,
    len: u64,
    pages_used: u64,
    marker: PhantomData<V>,
}

impl<V: Pod> DenseMap<V> {
    /// The largest key a dense map accepts.
    ///
    /// The page table grows with the largest key rather than with the number of keys, so a
    /// key that is not an identifier but a hash would ask for a table no filesystem should
    /// be asked for. The bound is far above what identifiers reach -- OpenStreetMap node
    /// identifiers are around 1.3 × 10^10 -- and far below where the table stops being a
    /// file.
    pub const MAX_KEY: u64 = (1 << 40) - 1;

    /// Opens the map held in a directory, creating it if it does not exist.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be created or its files cannot be mapped, or if it
    /// holds a map of values of a different width, which would otherwise be read as
    /// nonsense.
    pub fn open(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        let pages = Slots::new(Self::page_bytes(), FILE_SEGMENT_BYTES);
        Self::from_memories(
            Memory::open(&directory.join("table"), FILE_SEGMENT_BYTES)?,
            Memory::open(&directory.join("presence"), FILE_SEGMENT_BYTES)?,
            Memory::open(&directory.join("pages"), pages.segment_bytes())?,
            pages,
        )
    }

    /// Creates an empty map on the heap, which is gone when it is dropped.
    ///
    /// # Panics
    ///
    /// Panics if `V` is zero-sized, which no stored type is. Nothing else here can fail: a
    /// fresh memory records no layout to disagree with.
    #[must_use]
    pub fn anonymous() -> Self {
        let pages = Slots::new(Self::page_bytes(), HEAP_SEGMENT_BYTES);
        Self::from_memories(
            Memory::anonymous(HEAP_SEGMENT_BYTES),
            Memory::anonymous(HEAP_SEGMENT_BYTES),
            Memory::anonymous(pages.segment_bytes()),
            pages,
        )
        .expect("a fresh memory holds no conflicting layout")
    }

    /// The bytes one page of values takes, which is the only width `V` decides.
    fn page_bytes() -> u64 {
        KEYS_PER_PAGE * size_of::<V>() as u64
    }

    fn from_memories(
        mut table: Memory,
        presence: Memory,
        pages: Memory,
        page_slots: Slots,
    ) -> io::Result<Self> {
        table.claim(PAGE_SHIFT_OFFSET, u64::from(PAGE_SHIFT), "pages of 2^")?;
        table.claim(VALUE_BYTES_OFFSET, size_of::<V>() as u64, "values of")?;
        Ok(Self {
            len: table.field(LEN_OFFSET),
            pages_used: table.field(PAGES_OFFSET),
            table,
            presence,
            pages,
            page_slots,
            marker: PhantomData,
        })
    }

    /// The ordinal of a key's page, or `None` while nothing in that page has been written.
    fn page_of(&self, key: u64) -> Option<u64> {
        let bytes = self.table.read((key >> PAGE_SHIFT) * 8, 8)?;
        let stored = u64::from_le_bytes(bytes.try_into().ok()?);
        stored.checked_sub(1)
    }

    /// Where a slot's presence bit lives, and which bit of that byte it is.
    fn presence_bit(page: u64, slot: u64) -> (u64, u8) {
        (
            page * PRESENCE_BYTES_PER_PAGE + slot / 8,
            1 << (slot % 8) as u8,
        )
    }

    fn value_position(&self, page: u64, slot: u64) -> u64 {
        self.page_slots.position(page) + slot * size_of::<V>() as u64
    }

    /// Gives a key's page the next ordinal and records it in the table.
    fn allocate_page(&mut self, key: u64) -> io::Result<u64> {
        let page = self.pages_used;
        self.table
            .write((key >> PAGE_SHIFT) * 8, &(page + 1).to_le_bytes())?;
        self.pages_used += 1;
        self.table.set_field(PAGES_OFFSET, self.pages_used);
        Ok(page)
    }
}

impl<V: Pod> Map<V> for DenseMap<V> {
    fn get(&self, key: u64) -> Option<V> {
        let page = self.page_of(key)?;
        let slot = key & SLOT_MASK;
        let (position, mask) = Self::presence_bit(page, slot);
        if self.presence.read(position, 1)?[0] & mask == 0 {
            return None;
        }
        let bytes = self
            .pages
            .read(self.value_position(page, slot), size_of::<V>())?;
        Some(bytemuck::pod_read_unaligned(bytes))
    }

    fn insert(&mut self, key: u64, value: V) -> io::Result<()> {
        if key > Self::MAX_KEY {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "the key {key} is above the largest a dense map indexes, {}",
                    Self::MAX_KEY
                ),
            ));
        }
        let page = if let Some(page) = self.page_of(key) {
            page
        } else {
            self.allocate_page(key)?
        };
        let slot = key & SLOT_MASK;

        // The value before the presence bit. A run that stops between the two leaves a key
        // that reads as absent, which is a key that was never written; the other order would
        // leave one that reads as present over whatever the page held.
        self.pages
            .write(self.value_position(page, slot), bytemuck::bytes_of(&value))?;

        let (position, mask) = Self::presence_bit(page, slot);
        let mut was_present = false;
        self.presence.update(position, 1, |byte| {
            was_present = byte[0] & mask != 0;
            byte[0] |= mask;
        })?;
        if !was_present {
            self.len += 1;
            self.table.set_field(LEN_OFFSET, self.len);
        }
        Ok(())
    }

    fn len(&self) -> u64 {
        self.len
    }

    fn flush(&self) -> io::Result<()> {
        self.table.flush()?;
        self.presence.flush()?;
        self.pages.flush()
    }
}

impl<V: Pod> std::fmt::Debug for DenseMap<V> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DenseMap")
            .field("len", &self.len)
            .field("pages", &self.pages_used)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_what_was_put_in_it() {
        let mut map = DenseMap::anonymous();
        for key in 0u64..5000 {
            map.insert(key, key * 2).unwrap();
        }
        assert_eq!(map.len(), 5000);
        for key in 0u64..5000 {
            assert_eq!(map.get(key), Some(key * 2));
        }
        assert_eq!(map.get(5000), None);
    }

    #[test]
    fn a_zero_value_is_not_an_absent_key() {
        let mut map = DenseMap::anonymous();
        map.insert(7, 0u64).unwrap();
        assert_eq!(map.get(7), Some(0), "written, and zero");
        assert_eq!(map.get(8), None, "never written");
    }

    #[test]
    fn keys_far_apart_touch_one_page_each() {
        let mut map = DenseMap::anonymous();
        map.insert(0, 1u32).unwrap();
        map.insert(1_000_000, 2u32).unwrap();
        map.insert(2_000_000, 3u32).unwrap();
        assert_eq!(map.get(1_000_000), Some(2));
        assert_eq!(map.get(999_999), None);
        assert_eq!(map.len(), 3);
        assert_eq!(map.pages_used, 3);
    }

    #[test]
    fn holds_values_of_any_width() {
        // Twenty-four bytes: a page of them is 24_576, which divides no segment. Keys are
        // spread across several pages so that the layout is exercised, not just the first.
        let mut map = DenseMap::anonymous();
        for key in 0u32..20_000 {
            let value = [f64::from(key), 0.0, 0.0];
            map.insert(u64::from(key) * 3, value).unwrap();
        }
        assert_eq!(map.len(), 20_000);
        for key in 0u32..20_000 {
            let at = u64::from(key) * 3;
            assert_eq!(map.get(at), Some([f64::from(key), 0.0, 0.0]), "key {key}");
            assert_eq!(map.get(at + 1), None);
        }
    }

    #[test]
    fn replacing_a_value_leaves_the_count_alone() {
        let mut map = DenseMap::anonymous();
        map.insert(3, 1u64).unwrap();
        map.insert(3, 2u64).unwrap();
        assert_eq!(map.get(3), Some(2));
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn rejects_a_key_that_would_ask_for_an_impossible_table() {
        let mut map = DenseMap::anonymous();
        let beyond = DenseMap::<u64>::MAX_KEY + 1;
        assert!(map.insert(beyond, 1u64).is_err());
        assert_eq!(map.get(beyond), None);
    }

    #[test]
    fn reopens_with_its_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coordinates");

        let mut map = DenseMap::open(&path).unwrap();
        map.insert(1, [6.63f64, 46.52]).unwrap();
        map.insert(8_000_000_000, [7.44f64, 46.95]).unwrap();
        drop(map);

        let map = DenseMap::<[f64; 2]>::open(&path).unwrap();
        assert_eq!(map.len(), 2);
        assert_eq!(map.get(1), Some([6.63, 46.52]));
        assert_eq!(map.get(8_000_000_000), Some([7.44, 46.95]));
        assert_eq!(map.get(2), None);
    }

    #[test]
    fn refuses_to_reopen_as_a_different_width() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("map");

        let mut map = DenseMap::open(&path).unwrap();
        map.insert(1, 1u64).unwrap();
        drop(map);

        assert!(DenseMap::<u32>::open(&path).is_err());
    }
}
