//! A map for keys that are spread thin, but arrive in order.

use std::fs;
use std::io;
use std::path::Path;

use bytemuck::Pod;

use crate::List;
use crate::map::Map;

/// Keys per block, as a power of two. One block is the window a lookup ends up searching,
/// and one sample is what it costs: at 256, the samples are a four-hundredth of the keys and
/// the final search is at most eight probes inside two kilobytes.
const BLOCK_SHIFT: u32 = 8;
const KEYS_PER_BLOCK: u64 = 1 << BLOCK_SHIFT;

/// A map from increasing `u64` keys to fixed-size values, for keys spread across their range.
///
/// Where a [`crate::DenseMap`] would pay a page for every key that stands alone, this pays
/// only for the keys it holds: they go into a list, in the order they arrive, next to a list
/// of their values. Nothing is reserved for the keys in between.
///
/// The price is that a lookup has to search. A plain binary search over a planet's keys
/// would be thirty-odd probes into a file, each its own page fault. So every 256th key is
/// also copied into a list of samples, small enough to stay in memory: a lookup searches
/// the samples to find the one block the key could be in, then searches that block, which is
/// two kilobytes and so a page or two. The samples grow with the number of keys, not with
/// the range they are drawn from, which is what makes this the map for an extract -- a
/// county's worth of nodes carries a county's worth of index, whatever identifiers the
/// planet has reached.
///
/// Keys must be inserted in increasing order. That is not a limitation in practice: the
/// files this indexes are written in identifier order. It is what lets the keys be a sorted
/// list without ever being sorted.
///
/// # Example
///
/// ```
/// # use arpentry_store::{Map, SparseMap};
/// let mut coordinates = SparseMap::anonymous();
/// coordinates.insert(21_611_356, [6.63f64, 46.52])?;
/// coordinates.insert(8_004_112_009, [7.44f64, 46.95])?;
///
/// assert_eq!(coordinates.get(8_004_112_009), Some([7.44, 46.95]));
/// assert_eq!(coordinates.get(21_611_357), None);
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct SparseMap<V: Pod> {
    /// Every 256th key, so that a lookup narrows to one block before it touches the keys.
    samples: List<u64>,
    keys: List<u64>,
    values: List<V>,
}

impl<V: Pod> SparseMap<V> {
    /// Opens the map held in a directory, creating it if it does not exist.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be created or its files cannot be mapped, if it holds a
    /// map of values of a different width, or if it holds a key list and a value list of
    /// different lengths, which is what a run killed mid-insert leaves behind.
    pub fn open(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        Self::from_lists(
            List::open(&directory.join("samples"))?,
            List::open(&directory.join("keys"))?,
            List::open(&directory.join("values"))?,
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
        Self::from_lists(List::anonymous(), List::anonymous(), List::anonymous())
            .expect("fresh lists are empty and so agree")
    }

    fn from_lists(samples: List<u64>, keys: List<u64>, values: List<V>) -> io::Result<Self> {
        if keys.len() != values.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "the map holds {} keys and {} values",
                    keys.len(),
                    values.len()
                ),
            ));
        }
        Ok(Self {
            samples,
            keys,
            values,
        })
    }

    /// The index of a key in the key list, or `None` if the map does not hold it.
    fn index_of(&self, key: u64) -> Option<u64> {
        // The samples partition the keys: find the last one that does not exceed the key,
        // and the key can only be in the block it opens.
        let block = last_at_most(0, self.samples.len(), key, |index| self.samples.get(index))?;
        let start = block * KEYS_PER_BLOCK;
        let end = (start + KEYS_PER_BLOCK).min(self.keys.len());
        let index = last_at_most(start, end, key, |index| self.keys.get(index))?;
        (self.keys.get(index)? == key).then_some(index)
    }
}

/// The index of the last entry of `[start, end)` whose key does not exceed `key`, or `None`
/// if every entry exceeds it.
fn last_at_most(start: u64, end: u64, key: u64, at: impl Fn(u64) -> Option<u64>) -> Option<u64> {
    let (mut low, mut high) = (start, end);
    while low < high {
        let middle = low + (high - low) / 2;
        if at(middle)? <= key {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    (low > start).then(|| low - 1)
}

impl<V: Pod> Map<V> for SparseMap<V> {
    fn get(&self, key: u64) -> Option<V> {
        self.values.get(self.index_of(key)?)
    }

    /// # Errors
    ///
    /// Fails if the store cannot be grown, or if the key does not follow the one inserted
    /// before it. Out-of-order keys are a fact about the data rather than a mistake in the
    /// program -- the order comes from the file being read, and a file can be wrong -- so
    /// they are reported rather than fatal.
    fn insert(&mut self, key: u64, value: V) -> io::Result<()> {
        let index = self.keys.len();
        if let Some(last) = index.checked_sub(1).and_then(|last| self.keys.get(last))
            && key <= last
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "keys must increase, but {key} follows {last}; a DenseMap takes keys in \
                     any order"
                ),
            ));
        }
        if index.is_multiple_of(KEYS_PER_BLOCK) {
            self.samples.push(key)?;
        }
        self.keys.push(key)?;
        self.values.push(value)?;
        Ok(())
    }

    fn len(&self) -> u64 {
        self.keys.len()
    }

    fn flush(&self) -> io::Result<()> {
        self.samples.flush()?;
        self.keys.flush()?;
        self.values.flush()
    }
}

impl<V: Pod> std::fmt::Debug for SparseMap<V> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SparseMap")
            .field("len", &self.keys.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_what_was_put_in_it() {
        let mut map = SparseMap::anonymous();
        let keys: Vec<u64> = (0..10_000).map(|step| step * 7 + 3).collect();
        for &key in &keys {
            map.insert(key, key * 2).unwrap();
        }
        assert_eq!(map.len(), 10_000);
        for &key in &keys {
            assert_eq!(map.get(key), Some(key * 2), "key {key}");
            assert_eq!(map.get(key - 1), None, "the gap below {key}");
        }
    }

    #[test]
    fn misses_below_above_and_between() {
        let mut map = SparseMap::anonymous();
        map.insert(10, 1u64).unwrap();
        map.insert(20, 2u64).unwrap();
        assert_eq!(map.get(9), None);
        assert_eq!(map.get(15), None);
        assert_eq!(map.get(21), None);
        assert_eq!(map.get(10), Some(1));
        assert_eq!(map.get(20), Some(2));
    }

    #[test]
    fn an_empty_map_holds_nothing() {
        let map = SparseMap::<u64>::anonymous();
        assert!(map.is_empty());
        assert_eq!(map.get(0), None);
    }

    #[test]
    fn costs_nothing_for_the_range_it_skips() {
        // Two keys ten billion apart: a dense map would reach for a table of that range,
        // this holds two samples, two keys and two values.
        let mut map = SparseMap::anonymous();
        map.insert(1, 1u64).unwrap();
        map.insert(10_000_000_000, 2u64).unwrap();
        assert_eq!(map.get(10_000_000_000), Some(2));
        assert_eq!(map.samples.len(), 1, "both keys are in the first block");
    }

    #[test]
    fn refuses_a_key_out_of_order() {
        let mut map = SparseMap::anonymous();
        map.insert(2, 1u64).unwrap();

        let refused = map.insert(1, 2u64).expect_err("1 does not follow 2");
        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidInput);
        assert!(map.insert(2, 3u64).is_err(), "nor does a repeated key");

        // The map is unchanged by what it refused.
        assert_eq!(map.len(), 1);
        assert_eq!(map.get(2), Some(1));
    }

    #[test]
    fn reopens_with_its_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coordinates");

        let mut map = SparseMap::open(&path).unwrap();
        for key in 0..1000u64 {
            map.insert(
                key * 1_000_000,
                [f64::from(u32::try_from(key).unwrap()), 0.0],
            )
            .unwrap();
        }
        drop(map);

        let map = SparseMap::<[f64; 2]>::open(&path).unwrap();
        assert_eq!(map.len(), 1000);
        assert_eq!(map.get(999_000_000), Some([999.0, 0.0]));
        assert_eq!(map.get(999_000_001), None);
    }
}
