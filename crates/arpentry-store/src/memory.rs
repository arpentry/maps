//! Where the bytes of a collection live.
//!
//! Ported from `Memory.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use memmap2::{MmapMut, MmapOptions};

/// Bytes reserved at the start of a memory for the collection's own metadata.
///
/// A collection writes its size, its layout and whatever else it must recognise on reopen
/// here, so that a memory is self-describing and reopening one needs no side file.
pub(crate) const HEADER_BYTES: u64 = 4096;

/// The span of one segment of a mapped memory, and so the largest value it can hold.
pub(crate) const FILE_SEGMENT_BYTES: u64 = 1 << 30;

/// The span of one segment of an anonymous memory, where a segment is a real allocation and
/// a gigabyte of it would be paid for up front.
pub(crate) const HEAP_SEGMENT_BYTES: u64 = 1 << 20;

/// A growable address space made of fixed-size segments, on the heap or in a mapped file.
///
/// Collections address their bytes with a `u64` position and let this type turn it into a
/// segment and an offset. Keeping that arithmetic here is what lets a collection grow past
/// what one allocation can hold without ever moving what it has already written: growth
/// appends a segment, and every position handed out before it stays valid.
///
/// A memory does not know what its bytes mean. It never interprets them, and it hands out
/// slices rather than values, so the layout of a page or a record stays the secret of the
/// collection that wrote it.
///
/// Segments are zero-filled when they appear, whether they were allocated or mapped from a
/// hole in a sparse file. Collections rely on that: it is how [`crate::DenseMap`] tells a
/// slot it has written from one it has not.
///
/// A file-backed memory is durable without [`Memory::flush`]: its segments are shared
/// mappings, so writes reach the page cache and survive the process. `flush` is for
/// surviving the machine.
pub(crate) struct Memory {
    /// The file the segments are mapped from, or `None` for a heap memory.
    file: Option<File>,
    segment_bytes: u64,
    segment_shift: u32,
    segment_mask: u64,
    header: Segment,
    /// Segment `i` at index `i`. Dense: a segment exists exactly while `i < segments.len()`.
    segments: Vec<Segment>,
}

impl Memory {
    /// Opens the memory held in a file, creating it if it does not exist and mapping the
    /// segments it already holds.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be opened, sized or mapped.
    pub(crate) fn open(path: &Path, segment_bytes: u64) -> io::Result<Self> {
        debug_assert!(segment_bytes.is_power_of_two());
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        if file.metadata()?.len() < HEADER_BYTES {
            file.set_len(HEADER_BYTES)?;
        }
        let header = Segment::Mapped(map(&file, 0, HEADER_BYTES)?);
        // Whatever lies past the header is the segments a previous run wrote.
        let count = (file.metadata()?.len() - HEADER_BYTES) / segment_bytes;
        let segments = (0..count)
            .map(|index| {
                map(&file, HEADER_BYTES + index * segment_bytes, segment_bytes).map(Segment::Mapped)
            })
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            file: Some(file),
            segment_bytes,
            segment_shift: segment_bytes.trailing_zeros(),
            segment_mask: segment_bytes - 1,
            header,
            segments,
        })
    }

    /// Creates an empty memory on the heap, which is gone when it is dropped.
    pub(crate) fn anonymous(segment_bytes: u64) -> Self {
        debug_assert!(segment_bytes.is_power_of_two());
        Self {
            file: None,
            segment_bytes,
            segment_shift: segment_bytes.trailing_zeros(),
            segment_mask: segment_bytes - 1,
            header: Segment::zeroed(HEADER_BYTES),
            segments: Vec::new(),
        }
    }

    /// A metadata field, or zero where the collection has not written one.
    ///
    /// The header is a plain byte array and every collection places its own fields in it;
    /// what they share is that a field is eight little-endian bytes at an offset the
    /// collection chooses. Unaligned, which costs nothing at this rate and leaves the
    /// choice of offsets free.
    pub(crate) fn field(&self, offset: usize) -> u64 {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&self.header.bytes()[offset..offset + 8]);
        u64::from_le_bytes(bytes)
    }

    /// Writes a metadata field.
    pub(crate) fn set_field(&mut self, offset: usize, value: u64) {
        self.header.bytes_mut()[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    /// Records a fact about the layout, or fails if the memory already records another.
    ///
    /// What keeps a collection from reading a file written under a different layout as
    /// though it were its own -- values of another width, pages of another size. A field
    /// that has never been written reads as zero, which is how a memory with no layout yet
    /// is told from one that disagrees; a fact worth claiming is therefore never zero.
    ///
    /// # Errors
    ///
    /// Fails with [`io::ErrorKind::InvalidData`] if the memory records a different value.
    pub(crate) fn claim(&mut self, offset: usize, value: u64, what: &str) -> io::Result<()> {
        debug_assert_ne!(value, 0, "zero is how an unwritten field reads");
        match self.field(offset) {
            0 => {
                self.set_field(offset, value);
                Ok(())
            }
            recorded if recorded == value => Ok(()),
            recorded => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("this store records {what} of {recorded}, not {value}"),
            )),
        }
    }

    /// The bytes at a position, or `None` where nothing has been written yet.
    ///
    /// A read never crosses a segment boundary; a caller that lays values out so that one
    /// would gets `None` rather than the wrong bytes.
    pub(crate) fn read(&self, position: u64, len: usize) -> Option<&[u8]> {
        let index = usize::try_from(position >> self.segment_shift).ok()?;
        let offset = usize::try_from(position & self.segment_mask).ok()?;
        let end = offset.checked_add(len)?;
        self.segments.get(index)?.bytes().get(offset..end)
    }

    /// Writes bytes at a position, growing the memory to reach it.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be extended or mapped. Panics if the write would cross a
    /// segment boundary, which is a layout mistake in the calling collection rather than a
    /// condition it could recover from.
    pub(crate) fn write(&mut self, position: u64, bytes: &[u8]) -> io::Result<()> {
        self.update(position, bytes.len(), |destination| {
            destination.copy_from_slice(bytes);
        })
    }

    /// Applies `edit` to the bytes at a position, growing the memory to reach it.
    ///
    /// The read-modify-write a bitmap needs, without the copy in and out that doing it with
    /// [`Memory::read`] and [`Memory::write`] would cost.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be extended or mapped.
    pub(crate) fn update(
        &mut self,
        position: u64,
        len: usize,
        edit: impl FnOnce(&mut [u8]),
    ) -> io::Result<()> {
        let index = usize::try_from(position >> self.segment_shift).map_err(|_| too_large())?;
        let offset = usize::try_from(position & self.segment_mask).map_err(|_| too_large())?;
        self.reserve(index)?;
        edit(&mut self.segments[index].bytes_mut()[offset..offset + len]);
        Ok(())
    }

    /// The bytes from a position to the end of its segment.
    ///
    /// A collection whose values vary in size uses this to tell whether the next one fits
    /// where it stands, or has to start the following segment.
    pub(crate) fn remaining(&self, position: u64) -> u64 {
        self.segment_bytes - (position & self.segment_mask)
    }

    /// The span of one segment, and so the largest value a collection may store.
    pub(crate) fn segment_bytes(&self) -> u64 {
        self.segment_bytes
    }

    /// Writes the dirty pages back to disk, so that the memory survives the machine and not
    /// only the process.
    ///
    /// # Errors
    ///
    /// Fails if the file cannot be synchronised.
    pub(crate) fn flush(&self) -> io::Result<()> {
        self.header.flush()?;
        for segment in &self.segments {
            segment.flush()?;
        }
        Ok(())
    }

    /// Makes segment `index` exist, and every segment before it.
    fn reserve(&mut self, index: usize) -> io::Result<()> {
        while self.segments.len() <= index {
            let next = self.segments.len() as u64;
            let segment = match &self.file {
                Some(file) => {
                    let offset = HEADER_BYTES + next * self.segment_bytes;
                    // A sparse file: the length covers the segment, the blocks follow the
                    // writes. An index over keys that leave holes pays for the holes only
                    // on a filesystem that cannot represent them.
                    file.set_len(offset + self.segment_bytes)?;
                    Segment::Mapped(map(file, offset, self.segment_bytes)?)
                }
                None => Segment::zeroed(self.segment_bytes),
            };
            self.segments.push(segment);
        }
        Ok(())
    }
}

/// Where items of a fixed width go in a memory, so that none straddles a segment.
///
/// A collection of fixed-size items would like to address item `i` at `i * width`, but that
/// lays an item across a segment boundary whenever the width does not divide the segment.
/// The obvious answers are both bad: refusing widths that do not divide a segment rejects
/// ordinary types -- a three-dimensional coordinate is twenty-four bytes, a rectangle and an
/// index thirty-six -- and dividing at every access puts a division in front of every read.
///
/// So a segment holds a *power of two* items, rounded down from as many as would fit, and an
/// index splits into a segment and a slot with a shift and a mask. The cost is the tail of
/// each segment that the rounding leaves over: for a thirty-six byte item, sixteen thousand
/// of them fill 576 MiB of a 1 GiB segment and the rest is never addressed. In a file that
/// tail is a hole, and holes cost no blocks; on the heap it is real, and bounded by half a
/// segment. For a width that is a power of two -- which every type this crate stores today
/// is -- the rounding is exact and the tail is empty.
pub(crate) enum Slots {
    /// Items fill a segment exactly, leaving no tail, so a position is one multiplication.
    ///
    /// Not a second way of being right: when the width divides the segment, the general
    /// formula below reduces to `index * width` term by term. It is the same answer along a
    /// shorter path, and the path is what matters here -- the arithmetic sits in front of a
    /// dependent load, so its latency adds to every miss rather than hiding behind one.
    /// Measured on the dense map, the short path is worth about a quarter of a lookup.
    Packed { width: u64, segment_bytes: u64 },
    /// Items leave a tail at the end of each segment, so an index splits before it scales.
    Tiled {
        width: u64,
        segment_bytes: u64,
        /// Items per segment, a power of two, so the split is a shift and a mask.
        shift: u32,
        mask: u64,
    },
}

impl Slots {
    /// Lays out items of `width` bytes in segments of about `target` bytes.
    ///
    /// A segment always holds at least one item, so an item wider than the target is given
    /// segments wide enough for it rather than refused. That is what makes a value type
    /// valid or invalid on its own terms, rather than according to which constructor a
    /// collection was opened with.
    ///
    /// # Panics
    ///
    /// Panics if `width` is zero, which no stored type has.
    pub(crate) fn new(width: u64, target: u64) -> Self {
        assert!(width > 0, "a stored item must have a size");
        let segment_bytes = target.max(width.next_power_of_two());
        let per_segment = previous_power_of_two(segment_bytes / width);
        if per_segment * width == segment_bytes {
            Slots::Packed {
                width,
                segment_bytes,
            }
        } else {
            Slots::Tiled {
                width,
                segment_bytes,
                shift: per_segment.trailing_zeros(),
                mask: per_segment - 1,
            }
        }
    }

    /// The span of a segment holding these items.
    pub(crate) fn segment_bytes(&self) -> u64 {
        match self {
            Slots::Packed { segment_bytes, .. } | Slots::Tiled { segment_bytes, .. } => {
                *segment_bytes
            }
        }
    }

    /// Where item `index` starts.
    pub(crate) fn position(&self, index: u64) -> u64 {
        match self {
            Slots::Packed { width, .. } => index * width,
            Slots::Tiled {
                width,
                segment_bytes,
                shift,
                mask,
            } => (index >> shift) * segment_bytes + (index & mask) * width,
        }
    }
}

/// The largest power of two that does not exceed `value`, which must not be zero.
fn previous_power_of_two(value: u64) -> u64 {
    debug_assert!(value > 0);
    1 << (u64::BITS - 1 - value.leading_zeros())
}

/// A span of bytes, mapped from a file or allocated on the heap.
enum Segment {
    Mapped(MmapMut),
    Heap(Box<[u8]>),
}

impl Segment {
    fn zeroed(len: u64) -> Self {
        Segment::Heap(vec![0; usize::try_from(len).expect("segment fits in memory")].into())
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Segment::Mapped(mapping) => mapping,
            Segment::Heap(bytes) => bytes,
        }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        match self {
            Segment::Mapped(mapping) => mapping,
            Segment::Heap(bytes) => bytes,
        }
    }

    fn flush(&self) -> io::Result<()> {
        match self {
            Segment::Mapped(mapping) => mapping.flush(),
            Segment::Heap(_) => Ok(()),
        }
    }
}

/// Maps a span of a file.
///
/// With [`map_read_only`], the one place in the workspace that needs `unsafe`, and the
/// reason the lint is `deny` rather than `forbid`. There is no safe way to map a file: the
/// borrow checker cannot reason about bytes another process can change, and mapping is what
/// lets an index larger than memory be read at all.
#[expect(
    unsafe_code,
    reason = "no safe API maps a file; the contract is stated below and held by every caller"
)]
fn map(file: &File, offset: u64, len: u64) -> io::Result<MmapMut> {
    // SAFETY: the mapping is sound as long as no other process writes the file or truncates
    // it while it is mapped. Every caller here maps a file it has just created or opened
    // under a directory a collection owns for the life of that collection, and only ever
    // extends it. A file another process edits underneath a live collection is outside the
    // contract, and is the same hazard a reader of that file would face without a mapping.
    unsafe {
        MmapOptions::new()
            .offset(offset)
            .len(usize::try_from(len).map_err(|_| too_large())?)
            .map_mut(file)
    }
}

/// Maps the whole of a file for reading. The other half of the one place `unsafe` is
/// needed; see [`map`].
#[expect(
    unsafe_code,
    reason = "no safe API maps a file; the contract is stated below and held by every caller"
)]
pub(crate) fn map_read_only(file: &File) -> io::Result<memmap2::Mmap> {
    // SAFETY: the mapping is sound as long as no process writes or truncates the file while
    // it is mapped. The only caller is `Mapped`, whose contract is that it maps files
    // written once and never changed afterwards: a file is replaced by renaming a new one
    // over its name, which leaves the mapped inode as it was.
    unsafe { MmapOptions::new().map(file) }
}

fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "the position is past what this machine can address",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes_across_segments() {
        let mut memory = Memory::anonymous(64);
        memory.write(0, b"first").unwrap();
        memory.write(200, b"fourth").unwrap();
        assert_eq!(memory.read(0, 5), Some(&b"first"[..]));
        assert_eq!(memory.read(200, 6), Some(&b"fourth"[..]));
    }

    #[test]
    fn unwritten_positions_read_as_absent_or_zero() {
        let memory = Memory::anonymous(64);
        assert_eq!(memory.read(0, 4), None, "no segment has been allocated");

        let mut memory = Memory::anonymous(64);
        memory.write(60, b"x").unwrap();
        assert_eq!(memory.read(0, 4), Some(&[0, 0, 0, 0][..]), "zero-filled");
    }

    #[test]
    fn a_read_stops_at_the_segment_boundary() {
        let mut memory = Memory::anonymous(64);
        memory.write(0, b"x").unwrap();
        assert_eq!(memory.read(62, 4), None);
    }

    #[test]
    fn remaining_counts_to_the_end_of_the_segment() {
        let memory = Memory::anonymous(64);
        assert_eq!(memory.remaining(0), 64);
        assert_eq!(memory.remaining(60), 4);
        assert_eq!(memory.remaining(64), 64);
    }

    #[test]
    fn a_file_memory_reopens_with_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory");

        let mut memory = Memory::open(&path, 1 << 12).unwrap();
        memory.write(0, b"header-adjacent").unwrap();
        memory.write(1 << 13, b"third segment").unwrap();
        memory.set_field(0, 7);
        drop(memory);

        let memory = Memory::open(&path, 1 << 12).unwrap();
        assert_eq!(memory.read(0, 15), Some(&b"header-adjacent"[..]));
        assert_eq!(memory.read(1 << 13, 13), Some(&b"third segment"[..]));
        assert_eq!(memory.field(0), 7);
    }

    #[test]
    fn slots_of_any_width_stay_inside_a_segment() {
        // Twenty-four is a coordinate in three dimensions, thirty-six a rectangle and an
        // index: the widths that a layout addressing by multiplication alone would refuse.
        for width in [1, 3, 8, 16, 24, 36, 100] {
            let slots = Slots::new(width, 1 << 10);
            let segment = slots.segment_bytes();
            let mut last = None;
            for index in 0..1000 {
                let position = slots.position(index);
                assert_eq!(
                    position / segment,
                    (position + width - 1) / segment,
                    "item {index} of {width} bytes straddles a segment of {segment}"
                );
                // Items are laid out in order and never overlap.
                if let Some(previous) = last {
                    assert!(
                        position >= previous,
                        "item {index} of {width} bytes went back"
                    );
                }
                last = Some(position + width);
            }
        }
    }

    #[test]
    fn a_wide_item_gets_a_segment_that_holds_it() {
        let slots = Slots::new(3000, 1 << 10);
        assert!(slots.segment_bytes() >= 3000);
        assert_eq!(slots.position(0), 0);
    }

    #[test]
    fn a_claimed_layout_admits_only_itself() {
        let mut memory = Memory::anonymous(64);
        assert!(memory.claim(0, 8, "values of").is_ok(), "nothing recorded");
        assert!(memory.claim(0, 8, "values of").is_ok(), "the same again");
        assert!(memory.claim(0, 16, "values of").is_err(), "a different one");
        assert!(memory.claim(8, 16, "pages of").is_ok(), "another field");
    }
}
