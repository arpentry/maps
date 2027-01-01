//! A map whose values do not have a fixed size.

use std::fs;
use std::io;
use std::path::Path;

use crate::map::{DenseMap, Map};
use crate::{Log, Record};

/// A map from `u64` keys to variable-size records.
///
/// Composed rather than built: the records go into a [`Log`], which hands back a position
/// for each, and any [`Map`] of `u64` values remembers where a key's record went. Nothing
/// here knows how a position is stored or how a record is encoded; it only knows that one
/// stands for the other.
///
/// That composition is the point. The map of positions is a type parameter, so the same
/// structure indexes a planet through a [`DenseMap`], a region through a
/// [`crate::SparseMap`], and a test through a [`std::collections::HashMap`], without a line
/// of it changing.
///
/// Replacing a key's record appends the new one and abandons the old, as a [`Log`] does.
///
/// # Example
///
/// ```
/// # use arpentry_store::{Map, RecordMap};
/// // The nodes each way refers to, in order.
/// let mut references = RecordMap::anonymous();
/// references.insert(4_001, vec![21_611_356u64, 21_611_357, 21_611_356])?;
///
/// assert_eq!(references.get(4_001), Some(vec![21_611_356, 21_611_357, 21_611_356]));
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct RecordMap<R: Record, M: Map<u64>> {
    positions: M,
    records: Log<R>,
}

impl<R: Record, M: Map<u64>> RecordMap<R, M> {
    /// Builds a map over a map of positions and a log of records, which must either both be
    /// empty or both come from the same map.
    pub fn new(positions: M, records: Log<R>) -> Self {
        Self { positions, records }
    }
}

impl<R: Record> RecordMap<R, DenseMap<u64>> {
    /// Opens the map held in a directory, creating it if it does not exist.
    ///
    /// The common case, spelled once: positions in a [`DenseMap`], records in a [`Log`],
    /// both under one directory. Compose [`RecordMap::new`] for anything else.
    ///
    /// # Errors
    ///
    /// Fails if the directory cannot be created or its files cannot be mapped.
    pub fn open(directory: &Path) -> io::Result<Self> {
        fs::create_dir_all(directory)?;
        Ok(Self::new(
            DenseMap::open(&directory.join("positions"))?,
            Log::open(&directory.join("records"))?,
        ))
    }

    /// Creates an empty map on the heap, which is gone when it is dropped.
    #[must_use]
    pub fn anonymous() -> Self {
        Self::new(DenseMap::anonymous(), Log::anonymous())
    }
}

impl<R: Record, M: Map<u64>> Map<R> for RecordMap<R, M> {
    fn get(&self, key: u64) -> Option<R> {
        self.records.get(self.positions.get(key)?)
    }

    fn insert(&mut self, key: u64, value: R) -> io::Result<()> {
        let position = self.records.append(&value)?;
        self.positions.insert(key, position)
    }

    fn len(&self) -> u64 {
        self.positions.len()
    }

    fn flush(&self) -> io::Result<()> {
        self.positions.flush()?;
        self.records.flush()
    }
}

impl<R: Record, M: Map<u64>> std::fmt::Debug for RecordMap<R, M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RecordMap")
            .field("len", &self.positions.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::SparseMap;

    #[test]
    fn holds_lists_of_references() {
        let mut map = RecordMap::anonymous();
        map.insert(1, vec![10u64, 11, 12]).unwrap();
        map.insert(2, vec![]).unwrap();
        assert_eq!(map.get(1), Some(vec![10, 11, 12]));
        assert_eq!(map.get(2), Some(vec![]));
        assert_eq!(map.get(3), None);
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn replacing_a_record_reads_back_the_new_one() {
        let mut map = RecordMap::anonymous();
        map.insert(1, vec![10u64]).unwrap();
        map.insert(1, vec![20u64, 21]).unwrap();
        assert_eq!(map.get(1), Some(vec![20, 21]));
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn any_map_of_positions_will_do() {
        let mut heap: RecordMap<Vec<u64>, HashMap<u64, u64>> =
            RecordMap::new(HashMap::new(), Log::anonymous());
        heap.insert(9_000_000_000, vec![1u64, 2]).unwrap();
        assert_eq!(heap.get(9_000_000_000), Some(vec![1, 2]));

        let mut sparse: RecordMap<Vec<u64>, SparseMap<u64>> =
            RecordMap::new(SparseMap::anonymous(), Log::anonymous());
        sparse.insert(9_000_000_000, vec![1u64, 2]).unwrap();
        assert_eq!(sparse.get(9_000_000_000), Some(vec![1, 2]));
    }

    #[test]
    fn reopens_with_its_records() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("references");

        let mut map = RecordMap::open(&path).unwrap();
        map.insert(4_001, vec![1u64, 2, 3]).unwrap();
        drop(map);

        let map = RecordMap::<Vec<u64>, _>::open(&path).unwrap();
        assert_eq!(map.get(4_001), Some(vec![1, 2, 3]));
        assert_eq!(map.len(), 1);
    }
}
