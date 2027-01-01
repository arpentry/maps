//! Maps from `u64` keys to values.

mod dense;
mod record_map;
mod sparse;

pub use dense::DenseMap;
pub use record_map::RecordMap;
pub use sparse::SparseMap;

use std::io;

/// A map from `u64` keys to values, however it stores them.
///
/// Stated as a capability so that the code that fills an index does not name the index it
/// fills. The same loop over a file serves a planet through a [`DenseMap`], a country
/// through a [`SparseMap`], and a test through a [`std::collections::HashMap`]; choosing
/// among them is a decision about the data, made once where the map is created, not a
/// decision the loop repeats.
///
/// The asymmetry between the two halves is deliberate. A missing key is an ordinary answer,
/// so [`Map::get`] returns `Option` and cannot fail. Storing a value can genuinely fail --
/// the disk fills, a mapping cannot be made -- so [`Map::insert`] returns a `Result` that
/// says so rather than a value the caller must interpret.
pub trait Map<V> {
    /// The value a key holds, or `None` if it holds none.
    fn get(&self, key: u64) -> Option<V>;

    /// Stores a value under a key, replacing whatever the key held.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be grown.
    fn insert(&mut self, key: u64, value: V) -> io::Result<()>;

    /// The number of keys.
    fn len(&self) -> u64;

    /// Whether the map holds no keys.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Writes the map back to disk, so that it survives the machine and not only the
    /// process.
    ///
    /// Part of the capability rather than of each map, so that one composed of several --
    /// see [`RecordMap`] -- can make itself durable without knowing what it was built from.
    /// A map that lives only in memory is already as durable as it will get, and takes the
    /// default.
    ///
    /// # Errors
    ///
    /// Fails if the store cannot be synchronised.
    fn flush(&self) -> io::Result<()> {
        Ok(())
    }
}

/// The map to reach for when the data fits in memory: an extract, a test, a fixture.
///
/// Implemented here so that the choice between a heap map and a mapped one is a choice of
/// type at one line, and never a second code path.
impl<V: Clone, S: std::hash::BuildHasher> Map<V> for std::collections::HashMap<u64, V, S> {
    fn get(&self, key: u64) -> Option<V> {
        std::collections::HashMap::get(self, &key).cloned()
    }

    fn insert(&mut self, key: u64, value: V) -> io::Result<()> {
        std::collections::HashMap::insert(self, key, value);
        Ok(())
    }

    fn len(&self) -> u64 {
        std::collections::HashMap::len(self) as u64
    }
}
