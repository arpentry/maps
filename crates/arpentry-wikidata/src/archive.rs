//! The archive: records in blocks, and a directory that says which block holds an item.
//!
//! ```text
//! header   48 bytes: magic, version, where the directory lies, how many items
//! blocks   gzip each: records in item order, a record being the item's distance from the
//!          one before, its length, and its fields
//! shared   the items of the shared section, as distances from the one before
//! slots    per block: its first item, its offset, its length; the shared section's first
//! ```
//!
//! **Blocks, not a range per record.** A directory entry per record is 3.6 M entries on the
//! planet, which would need the leaf directories of a tile archive and their round trips. An
//! entry per block of some thirty kilobytes is under a hundred thousand, held in memory, so
//! finding an item costs no read and fetching it costs one.
//!
//! **Two sections.** A brand is read in every city by every reader; a castle's own item, a
//! few times a month. Sorted by number alone, each block would hold one of the first and
//! thirty of the second, and keeping the brands warm would keep everything warm. So the
//! shared items have blocks of their own, and the directory holds their numbers, which
//! is what says which section to look in before any read (`docs/wikidata.md` §4).

use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use arpentry_io::AsyncReadAt;
use bytemuck::{Pod, Zeroable};

use crate::codec::{put_varint, varint};
use crate::error::{Error, Result};
use crate::item::Item;

/// What the first four bytes of an archive say it is.
const MAGIC: [u8; 4] = *b"ARWD";

/// The format this crate writes and reads.
const VERSION: u32 = 1;

/// The fixed head of an archive, read in one go before anything else.
const HEADER: usize = 48;

/// How many bytes of records a block holds before it is compressed.
///
/// A record is some five hundred bytes, so a block holds sixty or so and compresses to
/// about a third. Small enough that the read a card waits for is one small range, large
/// enough that the planet's directory stays under two megabytes.
const BLOCK: usize = 32 * 1024;

/// How many inflated blocks a reader keeps: a reader opening the card of one shop after
/// another reads the same brand's block each time.
const KEPT: usize = 16;

/// One line of the directory: the first item a block holds, and where its bytes are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
struct Slot {
    first: u64,
    offset: u64,
    length: u64,
}

const SLOT: usize = std::mem::size_of::<Slot>();

#[derive(Debug, Clone, PartialEq, Eq)]
struct Header {
    /// Where the shared items' numbers lie; the slots follow them.
    shared: Range<u64>,
    slots: Range<u64>,
    /// How many of the slots are the shared section's, which comes first.
    shared_slots: u64,
    items: u64,
}

impl Header {
    fn encode(&self) -> [u8; HEADER] {
        let mut bytes = [0u8; HEADER];
        bytes[0..4].copy_from_slice(&MAGIC);
        bytes[4..8].copy_from_slice(&VERSION.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.shared.start.to_le_bytes());
        bytes[16..24].copy_from_slice(&(self.shared.end - self.shared.start).to_le_bytes());
        bytes[24..32].copy_from_slice(&(self.slots.end - self.slots.start).to_le_bytes());
        bytes[32..40].copy_from_slice(&self.shared_slots.to_le_bytes());
        bytes[40..48].copy_from_slice(&self.items.to_le_bytes());
        bytes
    }

    fn decode(bytes: &[u8; HEADER]) -> Result<Self> {
        if bytes[0..4] != MAGIC {
            return Err(Error::NotAnArchive);
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes"));
        if version != VERSION {
            return Err(Error::UnsupportedVersion(version));
        }
        let at =
            |range: Range<usize>| u64::from_le_bytes(bytes[range].try_into().expect("eight bytes"));
        let after = |start: u64, length: u64| {
            start.checked_add(length).ok_or_else(|| Error::Malformed {
                detail: "a directory that runs past the largest offset there is".to_owned(),
            })
        };
        let start = at(8..16);
        let shared = after(start, at(16..24))?;
        let slots = after(shared, at(24..32))?;
        Ok(Self {
            shared: start..shared,
            slots: shared..slots,
            shared_slots: at(32..40),
            items: at(40..48),
        })
    }
}

/// A record ready to be written: its item, whether it is shared, and its fields' bytes.
#[derive(Debug, Clone)]
pub(crate) struct Record {
    pub(crate) item: u64,
    pub(crate) shared: bool,
    pub(crate) bytes: Vec<u8>,
}

/// What writing an archive came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Written {
    pub(crate) blocks: usize,
    pub(crate) bytes: u64,
}

/// Writes these records to `path`, beside it and renamed into place so that a reader sees
/// the whole archive or none of it.
pub(crate) fn write(records: Vec<Record>, path: &Path) -> Result<Written> {
    let (mut shared, mut rest): (Vec<Record>, Vec<Record>) =
        records.into_iter().partition(|record| record.shared);
    shared.sort_unstable_by_key(|record| record.item);
    rest.sort_unstable_by_key(|record| record.item);
    let items = (shared.len() + rest.len()) as u64;

    let directory = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    // The head is written last, once the directory's place is known, so its room is kept.
    file.write_all(&[0u8; HEADER])?;
    let mut at = HEADER as u64;

    let mut slots = Vec::new();
    for block in blocks(&shared) {
        slots.push(write_block(file.as_file_mut(), &mut at, block)?);
    }
    let shared_slots = slots.len() as u64;
    for block in blocks(&rest) {
        slots.push(write_block(file.as_file_mut(), &mut at, block)?);
    }

    let mut numbers = Vec::new();
    let mut previous = 0;
    for record in &shared {
        put_varint(&mut numbers, record.item - previous);
        previous = record.item;
    }
    file.write_all(&numbers)?;
    let shared_range = at..at + numbers.len() as u64;
    at = shared_range.end;
    let slot_bytes: Vec<u8> = slots.iter().flat_map(bytemuck::bytes_of).copied().collect();
    file.write_all(&slot_bytes)?;
    let slots_range = at..at + slot_bytes.len() as u64;

    let header = Header {
        shared: shared_range,
        slots: slots_range.clone(),
        shared_slots,
        items,
    };
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&header.encode())?;
    file.as_file_mut().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(Written {
        blocks: slots.len(),
        bytes: slots_range.end,
    })
}

/// Writes one block at `at`, compressed, and says where it went.
fn write_block(file: &mut std::fs::File, at: &mut u64, block: &[Record]) -> Result<Slot> {
    let first = block[0].item;
    let mut inflated = Vec::with_capacity(BLOCK + 1024);
    let mut previous = first;
    for record in block {
        put_varint(&mut inflated, record.item - previous);
        put_varint(&mut inflated, record.bytes.len() as u64);
        inflated.extend_from_slice(&record.bytes);
        previous = record.item;
    }
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(&inflated)?;
    let stored = encoder.finish()?;
    file.write_all(&stored)?;
    let slot = Slot {
        first,
        offset: *at,
        length: stored.len() as u64,
    };
    *at += slot.length;
    Ok(slot)
}

/// A section's records cut into blocks of about [`BLOCK`] bytes, in order.
fn blocks(records: &[Record]) -> impl Iterator<Item = &[Record]> {
    let mut rest = records;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut size = 0;
        let count = rest
            .iter()
            .take_while(|record| {
                // A block holds at least one record, however large.
                let fits = size == 0 || size + record.bytes.len() <= BLOCK;
                size += record.bytes.len();
                fits
            })
            .count();
        let (block, after) = rest.split_at(count);
        rest = after;
        Some(block)
    })
}

/// The archive, opened over anything that reads at an offset.
///
/// Opening it costs two reads -- the head, then the directory -- and finding an item costs
/// one, or none for a block read recently.
#[derive(Debug)]
pub struct Items<S> {
    source: S,
    /// The shared section's items, ascending.
    shared: Vec<u64>,
    slots: Vec<Slot>,
    /// Where the second section's slots begin.
    split: usize,
    count: u64,
    /// The blocks inflated most recently, freshest first, by offset. Behind a lock so that
    /// one reader serves a server's threads as well as a Worker's single one; it is never
    /// held across a read.
    opened: Mutex<Vec<(u64, Arc<Vec<u8>>)>>,
}

impl<S: AsyncReadAt> Items<S> {
    /// Opens the archive.
    pub async fn open(source: S) -> Result<Self> {
        let mut head = [0u8; HEADER];
        source.read_exact_at(&mut head, 0).await?;
        let header = Header::decode(&head)?;
        let whole = header.shared.start..header.slots.end;
        // Asked before any memory is: the length is only what the head says.
        if whole.end > source.len().await? {
            return Err(Error::Malformed {
                detail: "a directory past the archive's end".to_owned(),
            });
        }
        let length = usize::try_from(whole.end - whole.start).map_err(|_| Error::Malformed {
            detail: "a directory larger than this machine can hold".to_owned(),
        })?;
        let mut bytes = vec![0u8; length];
        source.read_exact_at(&mut bytes, whole.start).await?;
        let split_at = usize::try_from(header.shared.end - header.shared.start).unwrap_or(length);
        let (numbers, slot_bytes) = bytes.split_at(split_at.min(length));

        let mut shared = Vec::new();
        let mut rest = numbers;
        let mut previous = 0u64;
        while !rest.is_empty() {
            previous = varint(&mut rest)
                .and_then(|distance| previous.checked_add(distance))
                .ok_or_else(|| Error::Malformed {
                    detail: "a shared item that has no number".to_owned(),
                })?;
            shared.push(previous);
        }
        let (slots, rest) = slot_bytes.as_chunks::<SLOT>();
        if !rest.is_empty() {
            return Err(Error::Malformed {
                detail: format!(
                    "a directory of {} bytes is not whole slots",
                    slot_bytes.len()
                ),
            });
        }
        let slots: Vec<Slot> = slots
            .iter()
            .map(|slot| bytemuck::pod_read_unaligned(slot))
            .collect();
        let split = usize::try_from(header.shared_slots)
            .ok()
            .filter(|&split| split <= slots.len())
            .ok_or_else(|| Error::Malformed {
                detail: "more shared blocks than blocks".to_owned(),
            })?;
        // Each section ascends, which is what finds an item's block in it, and the blocks
        // come before the directory.
        let ascends = |slots: &[Slot]| slots.is_sorted_by_key(|slot| slot.first);
        let within = |slot: &Slot| {
            let end = slot.offset.checked_add(slot.length);
            end.is_some_and(|end| end <= whole.start)
        };
        if !ascends(&slots[..split]) || !ascends(&slots[split..]) || !slots.iter().all(within) {
            return Err(Error::Malformed {
                detail: "a directory whose blocks are out of order or out of place".to_owned(),
            });
        }
        Ok(Self {
            source,
            shared,
            slots,
            split,
            count: header.items,
            opened: Mutex::new(Vec::new()),
        })
    }

    /// How many items the archive holds.
    pub fn len(&self) -> u64 {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The record of this item, or `None` when the archive does not hold it: an item the
    /// map does not link to, or one the dump did not have.
    pub async fn get(&self, item: u64) -> Result<Option<Item>> {
        let section = if self.shared.binary_search(&item).is_ok() {
            &self.slots[..self.split]
        } else {
            &self.slots[self.split..]
        };
        // The block whose first item is the last at or before this one.
        let Some(slot) = section
            .partition_point(|slot| slot.first <= item)
            .checked_sub(1)
            .map(|at| section[at])
        else {
            return Ok(None);
        };
        let block = self.block(slot).await?;
        Ok(find(&block, slot.first, item).map(Item::decode))
    }

    /// A block, inflated, from memory if it was read recently.
    ///
    /// Two requests missing on the same block at once both read it. The archive is
    /// immutable, so the two reads cannot disagree, and holding the lock across a read to
    /// avoid it would serialize every request behind whichever is fetching.
    async fn block(&self, slot: Slot) -> Result<Arc<Vec<u8>>> {
        {
            let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(at) = opened.iter().position(|(offset, _)| *offset == slot.offset) {
                let entry = opened.remove(at);
                let block = Arc::clone(&entry.1);
                opened.insert(0, entry);
                return Ok(block);
            }
        }
        let length = usize::try_from(slot.length).map_err(|_| Error::Malformed {
            detail: "a block larger than this machine can hold".to_owned(),
        })?;
        let mut stored = vec![0u8; length];
        self.source.read_exact_at(&mut stored, slot.offset).await?;
        let mut inflated = Vec::with_capacity(BLOCK + 1024);
        flate2::read::GzDecoder::new(stored.as_slice()).read_to_end(&mut inflated)?;
        let block = Arc::new(inflated);
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        opened.retain(|(offset, _)| *offset != slot.offset);
        opened.insert(0, (slot.offset, Arc::clone(&block)));
        opened.truncate(KEPT);
        Ok(block)
    }
}

/// The fields of `item` in an inflated block whose first item is `first`. A block that
/// ends inside a record holds nothing past it.
fn find(mut block: &[u8], first: u64, item: u64) -> Option<&[u8]> {
    let mut current = first;
    while !block.is_empty() {
        current = current.checked_add(varint(&mut block)?)?;
        let length = usize::try_from(varint(&mut block)?).ok()?;
        let (fields, rest) = block.split_at_checked(length)?;
        if current == item {
            return Some(fields);
        }
        if current > item {
            return None;
        }
        block = rest;
    }
    None
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::item::Localized;

    fn record(item: u64, shared: bool, label: &str) -> Record {
        let mut bytes = Vec::new();
        Item {
            labels: vec![Localized {
                language: "en".to_owned(),
                text: label.to_owned(),
            }],
            ..Item::default()
        }
        .encode(&mut bytes);
        Record {
            item,
            shared,
            bytes,
        }
    }

    fn label(item: Option<Item>) -> Option<String> {
        Some(item?.labels.first()?.text.clone())
    }

    #[tokio::test]
    async fn an_item_is_found_in_its_section_and_nothing_else_is() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("switzerland.items");
        // Enough to fill several blocks, shared and not, interleaved in number.
        let mut records: Vec<Record> = (1..=3_000u64)
            .map(|item| record(item * 2, item % 10 == 0, &format!("item {}", item * 2)))
            .collect();
        records.reverse();
        let written = write(records, &path).unwrap();
        assert!(written.blocks > 2, "{written:?}");

        let items = Items::open(std::fs::read(&path).unwrap()).await.unwrap();
        assert_eq!(items.len(), 3_000);
        for item in [2, 20, 200, 2_000, 5_998, 6_000] {
            assert_eq!(
                label(items.get(item).await.unwrap()),
                Some(format!("item {item}"))
            );
        }
        // Between two items, before the first, past the last.
        for item in [1, 3, 21, 0, 6_002, u64::MAX] {
            assert_eq!(items.get(item).await.unwrap(), None, "{item}");
        }
    }

    #[tokio::test]
    async fn an_archive_of_nothing_holds_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("empty.items");
        write(Vec::new(), &path).unwrap();
        let items = Items::open(std::fs::read(&path).unwrap()).await.unwrap();
        assert!(items.is_empty());
        assert_eq!(items.get(42).await.unwrap(), None);
    }

    #[tokio::test]
    async fn bytes_that_are_not_an_archive_are_refused() {
        let error = Items::open(vec![0u8; HEADER]).await.unwrap_err();
        assert!(matches!(error, Error::NotAnArchive));
        let mut head = Header {
            shared: 48..48,
            slots: 48..48,
            shared_slots: 0,
            items: 0,
        }
        .encode();
        head[4] = 9;
        assert!(matches!(
            Items::open(head.to_vec()).await.unwrap_err(),
            Error::UnsupportedVersion(9)
        ));
    }

    #[tokio::test]
    async fn an_archive_with_a_byte_wrong_or_its_end_missing_is_answered_or_refused() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("few.items");
        // Labels that hardly compress, so that few of them fill more than one block.
        let label = |item: u64| {
            let mut digits = String::new();
            for i in 0..600 {
                let bits = (item * 1_000 + i).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let _ = write!(digits, "{bits:x}");
            }
            digits
        };
        let records = (1..=12u64)
            .map(|item| record(item * 300, item % 2 == 0, &label(item)))
            .collect();
        assert!(write(records, &path).unwrap().blocks > 3);
        let archive = std::fs::read(&path).unwrap();
        // The head and the directory; the blocks between them carry a checksum.
        let start = u64::from_le_bytes(archive[8..16].try_into().unwrap());
        let start = usize::try_from(start).unwrap();
        for at in (0..HEADER).chain(start..archive.len()) {
            for flip in [0x01, 0x80, 0xff] {
                let mut archive = archive.clone();
                archive[at] ^= flip;
                if let Ok(items) = Items::open(archive).await {
                    for item in [0, 300, 600, 3_000, 3_600, u64::MAX] {
                        let _ = items.get(item).await;
                    }
                }
            }
            assert!(Items::open(archive[..at].to_vec()).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_directory_that_would_find_the_wrong_block_is_refused() {
        // Two blocks of one item each, their slots exchanged.
        let slot = |first: u64| Slot {
            first,
            offset: 0,
            length: 0,
        };
        let archive = |slots: &[Slot], shared_slots: u64| {
            let end = 48 + (slots.len() * SLOT) as u64;
            let header = Header {
                shared: 48..48,
                slots: 48..end,
                shared_slots,
                items: 2,
            };
            let mut bytes = header.encode().to_vec();
            bytes.extend(slots.iter().flat_map(bytemuck::bytes_of));
            bytes
        };
        let opened = async |bytes: Vec<u8>| Items::open(bytes).await.is_ok();
        assert!(opened(archive(&[slot(3), slot(7)], 0)).await);
        assert!(!opened(archive(&[slot(7), slot(3)], 0)).await);
        // Across the two sections there is no order to keep.
        assert!(opened(archive(&[slot(7), slot(3)], 1)).await);
    }
}
