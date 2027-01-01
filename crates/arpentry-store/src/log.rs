//! A log of variable-size records.
//!
//! Ported from `AppendOnlyLog.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::io;
use std::marker::PhantomData;
use std::path::Path;

use crate::memory::{FILE_SEGMENT_BYTES, HEAP_SEGMENT_BYTES, Memory};
use crate::record::Record;

const LEN_OFFSET: usize = 0;
const END_OFFSET: usize = 8;

/// Bytes of framing before each record: its length, so that a reader knows where it ends.
const FRAME_BYTES: usize = 4;

/// Records appended back to back, each addressed by the position it was written at.
///
/// The counterpart to [`crate::List`] for values whose size is a property of the value: a
/// way's node references, a set of tags. A record is written once and never moved, so the
/// position [`Log::append`] returns stays valid for the life of the log, which is what lets
/// a map of positions stand in for a map of values -- see [`crate::RecordMap`].
///
/// A record never straddles a segment. One that does not fit in what is left of a segment
/// starts the next one instead, and the gap stays zero-filled; a zero-length frame is what
/// [`Log::iter`] reads as a gap, which is why the length is stored one greater than it is.
///
/// Nothing is ever overwritten. Appending a second record for a key leaves the first where
/// it is, unreferenced, and the space comes back only when the log is discarded. That is the
/// trade that keeps an append a single write: an index built in one pass never overwrites,
/// and one that patches a planet is better rebuilt than compacted.
pub struct Log<R: Record> {
    memory: Memory,
    /// The number of records, and the position the next one goes at.
    len: u64,
    end: u64,
    /// Reused by every append, so that encoding a record allocates nothing.
    scratch: Vec<u8>,
    marker: PhantomData<R>,
}

impl<R: Record> Log<R> {
    /// Opens the log held in a file, creating it if it does not exist and positioning it to
    /// append after the records it already holds.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened or mapped.
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self::from_memory(Memory::open(path, FILE_SEGMENT_BYTES)?))
    }

    /// Creates an empty log on the heap, which is gone when it is dropped.
    #[must_use]
    pub fn anonymous() -> Self {
        Self::from_memory(Memory::anonymous(HEAP_SEGMENT_BYTES))
    }

    fn from_memory(memory: Memory) -> Self {
        Self {
            len: memory.field(LEN_OFFSET),
            end: memory.field(END_OFFSET),
            memory,
            scratch: Vec::new(),
            marker: PhantomData,
        }
    }

    /// Appends a record and returns the position it was written at.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be extended or mapped, or if the encoded record is larger
    /// than a segment, which is a gigabyte for a log in a file.
    pub fn append(&mut self, record: &R) -> io::Result<u64> {
        self.scratch.clear();
        record.encode(&mut self.scratch);
        // One greater than the length, so that the zero a gap reads as is never a record.
        // Both this and the segment check below fail on the same oversized record; the
        // first is what makes the second unreachable rather than a panic.
        let frame = (FRAME_BYTES + self.scratch.len()) as u64;
        let Ok(length) = u32::try_from(self.scratch.len() + 1) else {
            return Err(self.oversized());
        };
        if frame > self.memory.segment_bytes() {
            return Err(self.oversized());
        }
        // Start the next segment rather than straddle the boundary.
        let mut position = self.end;
        if self.memory.remaining(position) < frame {
            position += self.memory.remaining(position);
        }
        self.memory.write(position, &length.to_le_bytes())?;
        // Copied through `update` rather than `write` so that the borrow of the scratch
        // buffer and the borrow of the memory stay separate fields of `self`.
        let len = self.scratch.len();
        self.memory
            .update(position + FRAME_BYTES as u64, len, |destination| {
                destination.copy_from_slice(&self.scratch);
            })?;

        self.end = position + frame;
        self.len += 1;
        self.memory.set_field(LEN_OFFSET, self.len);
        self.memory.set_field(END_OFFSET, self.end);
        Ok(position)
    }

    /// The record at a position, or `None` at a position nothing was appended at.
    #[must_use]
    pub fn get(&self, position: u64) -> Option<R> {
        let length = self.frame(position)?;
        let bytes = self.memory.read(position + FRAME_BYTES as u64, length)?;
        Some(R::decode(bytes))
    }

    fn oversized(&self) -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "a record of {} bytes does not fit in a segment of {}",
                self.scratch.len(),
                self.memory.segment_bytes()
            ),
        )
    }

    /// The number of records.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the log holds no records.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The records, in the order they were appended.
    pub fn iter(&self) -> impl Iterator<Item = R> + '_ {
        let mut position = 0;
        std::iter::from_fn(move || {
            while position < self.end {
                match self.frame(position) {
                    // A gap: the tail of a segment too short for the record that followed.
                    None => position += self.memory.remaining(position),
                    // The length is already in hand, so the payload is read straight from
                    // here rather than through `get`, which would read the frame again.
                    Some(length) => {
                        let record = self
                            .memory
                            .read(position + FRAME_BYTES as u64, length)
                            .map(R::decode);
                        position += (FRAME_BYTES + length) as u64;
                        return record;
                    }
                }
            }
            None
        })
    }

    /// Writes the log back to disk, so that it survives the machine and not only the
    /// process.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be synchronised.
    pub fn flush(&self) -> io::Result<()> {
        self.memory.flush()
    }

    /// The length of the record at a position, or `None` for a gap or unwritten bytes.
    fn frame(&self, position: u64) -> Option<usize> {
        let bytes = self.memory.read(position, FRAME_BYTES)?;
        let length = u32::from_le_bytes(bytes.try_into().ok()?);
        length.checked_sub(1).map(|length| length as usize)
    }
}

impl<R: Record> std::fmt::Debug for Log<R> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Log")
            .field("len", &self.len)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_and_reads_back_by_position() {
        let mut log = Log::anonymous();
        let first = log.append(&vec![1u64, 2, 3]).unwrap();
        let second = log.append(&vec![9u64]).unwrap();
        let empty = log.append(&Vec::<u64>::new()).unwrap();

        assert_eq!(log.get(first), Some(vec![1, 2, 3]));
        assert_eq!(log.get(second), Some(vec![9]));
        assert_eq!(log.get(empty), Some(vec![]), "an empty record is a record");
        assert_eq!(log.len(), 3);
    }

    #[test]
    fn a_record_never_straddles_a_segment() {
        // Fill a megabyte segment with ways of a hundred references, so that some record
        // meets the boundary and has to start the next segment.
        let mut log = Log::anonymous();
        let ways: Vec<Vec<u64>> = (0..40_000u64)
            .map(|way| (way * 100..way * 100 + 100).collect())
            .collect();
        let positions: Vec<u64> = ways
            .iter()
            .map(|way| log.append(way).unwrap())
            .collect::<Vec<_>>();

        for (way, position) in ways.iter().zip(&positions) {
            assert_eq!(log.get(*position).as_ref(), Some(way));
        }
        assert_eq!(log.iter().count(), ways.len(), "gaps are skipped, not read");
        assert!(log.iter().eq(ways), "iteration is append order");
    }

    #[test]
    fn reopens_and_appends_after_what_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("log");

        let mut log = Log::open(&path).unwrap();
        let first = log.append(&"Grand-Rue".to_string()).unwrap();
        drop(log);

        let mut log = Log::<String>::open(&path).unwrap();
        assert_eq!(log.get(first).as_deref(), Some("Grand-Rue"));
        let second = log.append(&"Rue du Lac".to_string()).unwrap();
        assert_ne!(first, second);
        assert_eq!(log.len(), 2);
        assert_eq!(log.iter().count(), 2);
    }

    #[test]
    fn nothing_was_appended_at_an_arbitrary_position() {
        let mut log = Log::anonymous();
        log.append(&vec![1u64]).unwrap();
        assert_eq!(log.get(1 << 20), None);
    }
}
