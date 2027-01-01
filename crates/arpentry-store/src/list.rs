//! A list of fixed-size values.

use std::io;
use std::marker::PhantomData;
use std::path::Path;

use bytemuck::Pod;

use crate::memory::{FILE_SEGMENT_BYTES, HEAP_SEGMENT_BYTES, Memory, Slots};

const LEN_OFFSET: usize = 0;
const VALUE_BYTES_OFFSET: usize = 8;

/// A growable list of fixed-size values, indexed by a `u64` and backed by a file.
///
/// The plainest thing this crate offers, and the one the others are built from: values in
/// the order they were pushed, found by arithmetic rather than by search. It holds more than
/// memory because the file behind it is mapped a segment at a time, and it holds more than
/// `usize::MAX` values on a 32-bit target because its index is a `u64`.
///
/// The value type carries its own layout: [`bytemuck::Pod`] means the value *is* its bytes,
/// so there is no codec to write and no schema to keep in step with the file. Any width will
/// do -- a value is never laid across a segment boundary, whatever its size. Values whose
/// size varies with the *value* rather than the type belong in a [`crate::Log`].
///
/// The list is durable without [`List::flush`], which is for surviving the machine rather
/// than the process. Its length is written as it grows, so a run that is killed reopens on
/// everything that had been pushed.
pub struct List<V: Pod> {
    memory: Memory,
    slots: Slots,
    len: u64,
    marker: PhantomData<V>,
}

impl<V: Pod> List<V> {
    /// Opens the list held in a file, creating it if it does not exist.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened or mapped, or if it holds a list of values of a
    /// different width, which would otherwise be read as nonsense.
    pub fn open(path: &Path) -> io::Result<Self> {
        let slots = Slots::new(value_bytes::<V>(), FILE_SEGMENT_BYTES);
        Self::from_memory(Memory::open(path, slots.segment_bytes())?, slots)
    }

    /// Creates an empty list on the heap, which is gone when it is dropped.
    ///
    /// # Panics
    ///
    /// Panics if `V` is zero-sized, which no stored type is. Nothing else here can fail: a
    /// fresh memory records no layout to disagree with.
    #[must_use]
    pub fn anonymous() -> Self {
        let slots = Slots::new(value_bytes::<V>(), HEAP_SEGMENT_BYTES);
        Self::from_memory(Memory::anonymous(slots.segment_bytes()), slots)
            .expect("a fresh memory holds no conflicting layout")
    }

    fn from_memory(mut memory: Memory, slots: Slots) -> io::Result<Self> {
        memory.claim(VALUE_BYTES_OFFSET, value_bytes::<V>(), "values of")?;
        Ok(Self {
            len: memory.field(LEN_OFFSET),
            memory,
            slots,
            marker: PhantomData,
        })
    }

    /// The value at an index, or `None` past the end of the list.
    #[must_use]
    pub fn get(&self, index: u64) -> Option<V> {
        if index >= self.len {
            return None;
        }
        let bytes = self
            .memory
            .read(self.slots.position(index), size_of::<V>())?;
        Some(bytemuck::pod_read_unaligned(bytes))
    }

    /// Appends a value and returns the index it was given.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be extended or mapped.
    pub fn push(&mut self, value: V) -> io::Result<u64> {
        let index = self.len;
        self.write(index, value)?;
        self.len = index + 1;
        self.memory.set_field(LEN_OFFSET, self.len);
        Ok(index)
    }

    /// Replaces the value at an index.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be extended or mapped.
    ///
    /// # Panics
    ///
    /// Panics past the end of the list, as indexing a slice does.
    pub fn set(&mut self, index: u64, value: V) -> io::Result<()> {
        assert!(
            index < self.len,
            "index {index} is past the end of the list"
        );
        self.write(index, value)
    }

    /// The number of values.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the list holds no values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The values, in order.
    pub fn iter(&self) -> impl Iterator<Item = V> + '_ {
        (0..self.len).filter_map(|index| self.get(index))
    }

    /// Writes the list back to disk, so that it survives the machine and not only the
    /// process.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be synchronised.
    pub fn flush(&self) -> io::Result<()> {
        self.memory.flush()
    }

    fn write(&mut self, index: u64, value: V) -> io::Result<()> {
        self.memory
            .write(self.slots.position(index), bytemuck::bytes_of(&value))
    }
}

impl<V: Pod> std::fmt::Debug for List<V> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("List")
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

fn value_bytes<V>() -> u64 {
    size_of::<V>() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_and_reads_back() {
        let mut list = List::anonymous();
        for value in 0u64..1000 {
            assert_eq!(list.push(value).unwrap(), value);
        }
        assert_eq!(list.len(), 1000);
        assert_eq!(list.get(0), Some(0));
        assert_eq!(list.get(999), Some(999));
        assert_eq!(list.get(1000), None);
    }

    #[test]
    fn grows_past_one_segment() {
        // A megabyte of segment holds 131_072 values of eight bytes.
        let mut list = List::anonymous();
        for value in 0u64..200_000 {
            list.push(value).unwrap();
        }
        assert_eq!(list.get(199_999), Some(199_999));
        assert_eq!(list.iter().sum::<u64>(), (0..200_000u64).sum::<u64>());
    }

    /// An entry of a packed spatial index: four bounds and the row they point at, as one
    /// unpadded block of thirty-six bytes. Padding would keep it out of a list whatever the
    /// layout, since a value that is not all bytes is not [`bytemuck::Pod`].
    type Entry = [u32; 9];

    fn entry(row: u32) -> Entry {
        [row, 0, row, 1, row, 0, row, 1, row]
    }

    #[test]
    fn holds_values_of_any_width() {
        // Three dimensions is twenty-four bytes, an index entry thirty-six. Neither divides
        // a segment, so both are laid out with the tail of each segment left unused.
        let mut coordinates = List::anonymous();
        for value in 0u32..100_000 {
            coordinates
                .push([f64::from(value), 0.0, f64::from(value)])
                .unwrap();
        }
        assert_eq!(coordinates.get(99_999), Some([99_999.0, 0.0, 99_999.0]));

        let mut entries = List::anonymous();
        for row in 0u32..100_000 {
            entries.push(entry(row)).unwrap();
        }
        assert_eq!(entries.get(99_999), Some(entry(99_999)));
        assert!(entries.iter().eq((0..100_000).map(entry)), "in order");
    }

    #[test]
    fn a_value_of_any_width_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("entries");

        let mut entries = List::open(&path).unwrap();
        for row in 0u32..50_000 {
            entries.push(entry(row)).unwrap();
        }
        drop(entries);

        let entries = List::<Entry>::open(&path).unwrap();
        assert_eq!(entries.len(), 50_000);
        assert_eq!(entries.get(49_999), Some(entry(49_999)));
    }

    #[test]
    fn replaces_a_value_in_place() {
        let mut list = List::anonymous();
        list.push(1u32).unwrap();
        list.push(2u32).unwrap();
        list.set(0, 9).unwrap();
        assert_eq!(list.get(0), Some(9));
        assert_eq!(list.get(1), Some(2));
    }

    #[test]
    fn reopens_with_its_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list");

        let mut list = List::open(&path).unwrap();
        list.push([1.0f64, 2.0]).unwrap();
        list.push([3.0f64, 4.0]).unwrap();
        drop(list);

        let list = List::<[f64; 2]>::open(&path).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list.get(1), Some([3.0, 4.0]));
    }

    #[test]
    fn refuses_to_reopen_as_a_different_width() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list");

        let mut list = List::open(&path).unwrap();
        list.push(1u64).unwrap();
        drop(list);

        assert!(List::<u32>::open(&path).is_err());
    }
}
