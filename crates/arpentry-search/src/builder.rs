//! Building the archive.
//!
//! One call, because the order of the steps is the archive's secret and not the caller's
//! business: sort the entries into tiers, cut each tier into shards a query can read whole,
//! write the shards, write the places a second time in shards cut by name, write every word
//! with the shards it occurs in, then the three directories that find them.
//!
//! The build holds its entries in memory until the last shard is written, so what it
//! holds of each is what bounds it: the record its shard will store ([`Records`]), 16 bytes
//! to cut and sort it by ([`Held`]), and every word once with the shards it occurs in. An
//! [`Entry`] itself is 656 bytes before its strings and was 1.2 kB held. Measured on a
//! region of 954,324 entries, 774,681 of them addresses: 69 MB of records, 73 bytes an
//! entry, 15 MB of keys, and a peak of 131 MB, 137 bytes an entry, beside the collections
//! the entries are read from, where holding entries peaked at 1.04 GB. The planet's 550
//! million are then about 75 GB.
//!
//! What would take less is spilling the records to a temporary file and keeping the keys:
//! 81 MB for the same region, at the cost of a file of 73 bytes an entry and a read for
//! every record. Not worth its failure paths while the records fit.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::io::{Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::Path;

use tempfile::NamedTempFile;

use crate::archive::{Directory, Header, MAX_DEPTH, Node, Shelves, Slot, TIER_COUNT, tier_of};
use crate::entry::{Entry, is_place};
use crate::error::{Error, Result};
use crate::normalize::{normalize, tokens};
use crate::shard;
use crate::whole::Whole;

/// How many entries a shard holds before it is cut in four.
///
/// The budget is one range read. Twenty thousand entries is a shard of a megabyte or so,
/// which is one read and one inflate, and it puts the planet at a few thousand shards --
/// a directory small enough to hold whole. Step 4 of `docs/search.md` §7 settles this from
/// a histogram over the real corpus; until then it is the middle of the range that section
/// argues for.
const BUDGET: usize = 20_000;

/// How many words a shard of the words index holds before the next one opens.
///
/// A word costs about ten bytes there -- seven in the transducer, as `docs/search.md` §3
/// measured the tokens, and a few for the shards it occurs in -- so a hundred thousand is
/// the megabyte a shard of entries runs to, and one read. Switzerland's two hundred
/// thousand words are then a few shards, and the planet's tens of millions a few hundred.
const WORDS: usize = 100_000;

/// What a build produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Summary {
    pub entries: u64,
    pub shards: usize,
    pub bytes: u64,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} entries in {} shards, {} bytes",
            self.entries, self.shards, self.bytes
        )
    }
}

/// Writes the gazetteer of these entries to `path`.
///
/// `landmarks` are those of them the world knows by name, each written once more as it is
/// known: with every name it goes by anywhere, and the prominence its fame is worth. Only a
/// reader who gives such a name, or most of it, is answered with that copy, from wherever
/// they are; every other query reads the entry as the map has it. The two are one thing by
/// their feature, their point and the name they are shown by, which have to agree.
///
/// The archive is built beside its destination and renamed into place, so a reader sees the
/// whole of it or none of it, never half.
pub fn build(
    entries: impl IntoIterator<Item = Entry>,
    landmarks: impl IntoIterator<Item = Entry>,
    path: &Path,
) -> Result<Summary> {
    // A tier per band of prominence: the zoom the map first writes a name at is also the
    // answer to how prominent it is.
    let mut records = Records::default();
    let mut tiers: Vec<Vec<Held>> = vec![Vec::new(); TIER_COUNT as usize];
    let mut places = Vec::new();
    let mut count: u64 = 0;
    for entry in entries {
        if entry.names.iter().all(|name| name.trim().is_empty()) {
            // A thing with no name is not a thing with a name in a place.
            continue;
        }
        let held = Held {
            along: along(entry.point),
            prominence: entry.prominence,
            record: records.push(&entry),
        };
        if is_place(entry.kind, entry.prominence) {
            places.push(held.named());
        }
        tiers[tier_of(entry.prominence) as usize].push(held);
        count += 1;
    }
    places.extend(landmarks.into_iter().map(|landmark| Named {
        prominence: landmark.prominence,
        record: records.push(&landmark),
        is_landmark: true,
    }));

    let mut file = beside(path)?;

    // The head is written last, once the directory's place is known, so its room is kept.
    let mut at = crate::archive::HEADER as u64;
    file.write_all(&[0u8; crate::archive::HEADER])?;

    // Every word a name is written with, and the shards it occurs in: what the words index
    // is made of. A shard is named by its turn among those written, until every shard has
    // its position in the directory.
    let mut slots: Vec<Slot> = Vec::new();
    let mut occurs: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (tier, mut held) in (0u8..).zip(tiers) {
        for (node, run) in cut(&mut held) {
            let held = &mut held[run];
            // Ascending prominence, so a postings list runs from what matters most: this is
            // what lets a query take the first few hundred and stop. Those of one
            // prominence keep the order the cut left them in.
            held.sort_unstable_by_key(|held| (held.prominence, held.along, held.record));
            let shard: Vec<&[u8]> = held.iter().map(|held| records.get(held.record)).collect();
            let bytes = shard::write(&shard)?;
            file.write_all(&bytes)?;
            let length = bytes.len() as u64;
            let turn = u32::try_from(slots.len()).map_err(|_| Error::Malformed {
                detail: "a gazetteer of more than four billion shards".to_owned(),
            })?;
            for word in words_of(&shard) {
                occurs.entry(word).or_default().push(turn);
            }
            slots.push(Slot {
                key: node.key(tier),
                offset: at,
                length,
            });
            at += length;
        }
    }
    file_in_key_order(&mut slots, &mut occurs);

    let places_shelves = write_places(&mut file, &mut at, &places, &records)?;

    let mut words_shelves = Vec::new();
    for (first, words) in shelve_words(occurs) {
        let bytes = shard::write_words(words)?;
        file.write_all(&bytes)?;
        let length = bytes.len() as u64;
        words_shelves.push((first, at..at + length));
        at += length;
    }

    finish(
        file,
        path,
        at,
        count,
        slots,
        &places_shelves,
        &words_shelves,
    )
}

/// Writes the gazetteer at `archive` again, to `path`, with these for its landmarks.
///
/// The archive [`build`] would write of the same entries and of `landmarks`, without the
/// entries: a landmark is in the places cut by name and nowhere else, so the rest is copied
/// as it lies. What the archive had for landmarks goes, unless it is a place itself. For
/// landmarks learnt or judged anew, where building again takes the whole map's entries.
///
/// The archive has to be of the format written today, since its records are kept.
pub fn rebuild(
    archive: &Path,
    landmarks: impl IntoIterator<Item = Entry>,
    path: &Path,
) -> Result<Summary> {
    let whole = Whole::open(archive)?;
    let mut records = Records::default();
    let mut places = Vec::new();
    // A place known by several names is in several shards, and is one.
    let mut seen = HashSet::new();
    for (_, stored) in whole.directories.places.iter() {
        let shard = whole.shard(stored)?;
        for head in shard.heads() {
            if is_place(head.kind, head.prominence) && seen.insert(head.record.to_vec()) {
                places.push(Named {
                    prominence: head.prominence,
                    record: records.keep(|block| block.extend_from_slice(head.record)),
                    is_landmark: false,
                });
            }
        }
    }
    drop(seen);
    places.extend(landmarks.into_iter().map(|landmark| Named {
        prominence: landmark.prominence,
        record: records.push(&landmark),
        is_landmark: true,
    }));

    let mut file = beside(path)?;
    // The shards cut in space stay where they are, so the directory of them does too, and
    // with it the words, which name shards by their place in the directory.
    let slots = whole.directories.shards.slots().to_vec();
    let mut at = slots
        .iter()
        .map(|slot| slot.stored().end)
        .max()
        .unwrap_or(crate::archive::HEADER as u64);
    whole.copy(0..at, &mut file)?;
    let places_shelves = write_places(&mut file, &mut at, &places, &records)?;
    let mut words_shelves = Vec::new();
    for (first, stored) in whole.directories.words.iter() {
        whole.copy(stored.clone(), &mut file)?;
        let length = stored.end - stored.start;
        words_shelves.push((first.clone(), at..at + length));
        at += length;
    }
    finish(
        file,
        path,
        at,
        whole.entries,
        slots,
        &places_shelves,
        &words_shelves,
    )
}

/// A file beside `path`, to be renamed to it once whole.
fn beside(path: &Path) -> Result<NamedTempFile> {
    let directory = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(directory)?;
    Ok(NamedTempFile::new_in(directory)?)
}

/// The shards of an index cut by key, each by the first key it holds and where it lies.
type Written = Vec<(String, Range<u64>)>;

/// Writes the places a second time, in shards cut by name, from `at` on, and leaves `at`
/// where they end.
///
/// A landmark goes in each shard by the names that fall in it, and the one it is shown by.
/// It has one in every language, eighty and more, so it is in dozens of shards: with all of
/// them in each, the planet's 14,386 landmarks made the largest shard 24 MB where it was 13,
/// of the 128 an isolate has. Nothing is lost, since a landmark answers only to the name
/// that was typed, and that one falls in the shard that was read.
fn write_places(
    file: &mut impl Write,
    at: &mut u64,
    places: &[Named],
    records: &Records,
) -> Result<Written> {
    let mut written = Written::new();
    let mut shelves = shelve(places, records).into_iter().peekable();
    while let Some((first, mut shelf)) = shelves.next() {
        let next = shelves.peek().map(|(next, _)| next.as_str());
        let falls_here = |name: &str| {
            let key = normalize(name);
            key >= first && next.is_none_or(|next| key.as_str() < next)
        };
        // The order they came in, for those of one prominence.
        shelf.sort_unstable_by_key(|held| (held.prominence, held.record));
        let shard: Vec<Cow<'_, [u8]>> = shelf
            .iter()
            .map(|held| {
                let record = records.get(held.record);
                if held.is_landmark {
                    Cow::Owned(shard::with_names(record, falls_here))
                } else {
                    Cow::Borrowed(record)
                }
            })
            .collect();
        let shard: Vec<&[u8]> = shard.iter().map(AsRef::as_ref).collect();
        let bytes = shard::write(&shard)?;
        file.write_all(&bytes)?;
        let length = bytes.len() as u64;
        written.push((first, *at..*at + length));
        *at += length;
    }
    Ok(written)
}

/// Writes the directories at `at`, where the shards end, and the head that says where they
/// are, and puts the file at `path`.
fn finish(
    mut file: NamedTempFile,
    path: &Path,
    at: u64,
    entries: u64,
    slots: Vec<Slot>,
    places: &Written,
    words: &Written,
) -> Result<Summary> {
    let shards = slots.len() + places.len() + words.len();
    let directory = Directory::encode(slots);
    file.write_all(&directory)?;
    let places = Shelves::encode(places);
    file.write_all(&places)?;
    let words = Shelves::encode(words);
    file.write_all(&words)?;
    let places_start = at + directory.len() as u64;
    let words_start = places_start + places.len() as u64;
    let end = words_start + words.len() as u64;

    file.seek(SeekFrom::Start(0))?;
    file.write_all(
        &Header {
            version: crate::archive::VERSION,
            directory: at..places_start,
            places: places_start..words_start,
            words: words_start..end,
            entries,
        }
        .encode(),
    )?;
    file.flush()?;
    file.persist(path).map_err(|error| error.error)?;

    Ok(Summary {
        entries,
        shards,
        bytes: end,
    })
}

/// Every entry of a build, each as the record its shard will store it as.
///
/// A record and not an [`Entry`], because the build holds every entry until the last shard
/// is written and an `Entry` is 656 bytes before its strings, nearly all of them the
/// details an address has none of: a record is the same entry in about a hundred. In
/// blocks, so that growing by one more block never copies the ones before it.
#[derive(Default)]
struct Records {
    blocks: Vec<Vec<u8>>,
}

/// Where a record lies among the [`Records`]. Records are written one after the other, so
/// the order of their places is the order they came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    block: u32,
    offset: u32,
}

impl Records {
    /// How many bytes a block is given: small beside what a build holds, and large beside
    /// a record.
    const BLOCK: usize = 1 << 24;

    /// Keeps the record of `entry`, and answers where.
    fn push(&mut self, entry: &Entry) -> Place {
        self.keep(|block| shard::put_record(block, entry))
    }

    /// Keeps the record `put` writes at the end of what it is given, and answers where.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a block is opened before the last would pass `BLOCK` bytes, and there are \
                  four billion blocks of them"
    )]
    fn keep(&mut self, put: impl FnOnce(&mut Vec<u8>)) -> Place {
        let full = self
            .blocks
            .last()
            .is_none_or(|block| block.len() >= Self::BLOCK);
        if full {
            // Room for the record that crosses the line, so a block is allocated once.
            self.blocks
                .push(Vec::with_capacity(Self::BLOCK + (1 << 16)));
        }
        let last = (self.blocks.len() - 1) as u32;
        let block = self.blocks.last_mut().expect("a block was just opened");
        let place = Place {
            block: last,
            offset: block.len() as u32,
        };
        // Its length before it, in a width that is known before the record is written.
        block.extend_from_slice(&[0; 4]);
        put(block);
        let length = (block.len() - place.offset as usize - 4) as u32;
        block[place.offset as usize..][..4].copy_from_slice(&length.to_le_bytes());
        place
    }

    /// The record kept at `place`, which [`keep`](Self::keep) answered.
    fn get(&self, place: Place) -> &[u8] {
        let block = &self.blocks[place.block as usize][place.offset as usize..];
        let (length, record) = block.split_at(4);
        let length = u32::from_le_bytes(length.try_into().expect("four bytes"));
        &record[..length as usize]
    }
}

/// What the build keeps of an entry beside its record: what it is cut and sorted by.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// Where its point lies along the curve of [`along`].
    along: u32,
    prominence: u8,
    record: Place,
}

impl Held {
    /// What the places cut by name keep of it.
    fn named(self) -> Named {
        Named {
            prominence: self.prominence,
            record: self.record,
            is_landmark: false,
        }
    }
}

/// What the build keeps of an entry written by name: what it is sorted by.
#[derive(Debug, Clone, Copy)]
struct Named {
    prominence: u8,
    record: Place,
    is_landmark: bool,
}

/// Every word the names of these records are written with, normalized as a query is.
fn words_of(records: &[&[u8]]) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    for name in records.iter().flat_map(|record| shard::names_of(record)) {
        let key = normalize(name);
        words.extend(tokens(&key).map(str::to_owned));
    }
    words
}

/// Puts the slots in key order, which is the directory's, and names each word's shards by
/// their position in it where they were named by their turn among those written.
///
/// A word is kept once for the whole build, with four bytes for each shard it occurs in,
/// and not once for each of those shards: an address's words are its street's and its
/// number, which every shard of a town repeats.
fn file_in_key_order(slots: &mut [Slot], occurs: &mut BTreeMap<String, Vec<u32>>) {
    let mut turns: Vec<u32> = (0u32..).take(slots.len()).collect();
    turns.sort_unstable_by_key(|&turn| slots[turn as usize].key);
    let mut positions = vec![0u32; slots.len()];
    for (position, turn) in (0u32..).zip(turns) {
        positions[turn as usize] = position;
    }
    slots.sort_unstable_by_key(|slot| slot.key);
    for shards in occurs.values_mut() {
        for shard in shards.iter_mut() {
            *shard = positions[*shard as usize];
        }
        shards.sort_unstable();
    }
}

/// Cuts the words index into shards by key: each word, with the positions of the shards it
/// occurs in, lands in the shard its key falls in.
fn shelve_words(occurs: BTreeMap<String, Vec<u32>>) -> Vec<(String, BTreeMap<String, Vec<u32>>)> {
    let mut shelves: Vec<(String, BTreeMap<String, Vec<u32>>)> = Vec::new();
    for (word, positions) in occurs {
        let full = shelves.last().is_none_or(|(_, held)| held.len() >= WORDS);
        if full {
            // The first shard runs from the start of the alphabet, as the places' does.
            let first = if shelves.is_empty() {
                String::new()
            } else {
                word.clone()
            };
            shelves.push((first, BTreeMap::new()));
        }
        if let Some((_, held)) = shelves.last_mut() {
            held.insert(word, positions);
        }
    }
    shelves
}

/// Cuts the places into shards by name: each is the run of keys from its first up to the
/// next shard's, and holds every place called by one of them.
///
/// A key is never split across two shards, so the one it falls in holds all of it. A place
/// known by several names -- `Genève`, `Genf` -- lands in each shard one of them falls in,
/// which costs a few copies and saves a second read for whoever typed the other spelling.
fn shelve(places: &[Named], records: &Records) -> Vec<(String, Vec<Named>)> {
    let mut keyed: Vec<(String, usize)> = Vec::new();
    for (at, place) in places.iter().enumerate() {
        let keys: BTreeSet<String> = shard::names_of(records.get(place.record))
            .into_iter()
            .map(normalize)
            .filter(|key| !key.is_empty())
            .collect();
        keyed.extend(keys.into_iter().map(|key| (key, at)));
    }
    keyed.sort();

    let mut shelves: Vec<(String, BTreeSet<usize>)> = Vec::new();
    let mut previous: Option<String> = None;
    for (key, at) in keyed {
        // A shard over budget closes at the next key, never inside one.
        let opens = previous.as_ref() != Some(&key);
        let full = shelves
            .last()
            .is_none_or(|(_, held)| opens && held.len() >= BUDGET);
        if full {
            // The first shard runs from the start of the alphabet, so that a key sorting
            // before every place still falls in one.
            let first = if shelves.is_empty() {
                String::new()
            } else {
                key.clone()
            };
            shelves.push((first, BTreeSet::new()));
        }
        if let Some((_, held)) = shelves.last_mut() {
            held.insert(at);
        }
        previous = Some(key);
    }
    shelves
        .into_iter()
        .map(|(first, held)| (first, held.into_iter().map(|at| places[at]).collect()))
        .collect()
}

/// Cuts a tier's entries into the shards of an adaptive quadtree: puts them in an order
/// in which the entries of every node are a run, and gives each shard as its node and its
/// run.
///
/// A node splits into its four children only when it is over budget, so depth follows
/// density: open country stops shallow, a city centre descends. A node at the deepest level
/// keeps what it has -- one oversized shard somewhere is a better answer than a build that
/// does not terminate.
///
/// In place, and by the curve alone. Handing every node a list of its own entries held a
/// tier several times over while it was cut, each level's lists growing as the one above
/// emptied. Sorted once along [`along`], the entries of a node lie together whatever its
/// depth, and cutting it is finding where each child's run ends; and since the curve says
/// which node of every depth holds a point, the point itself is not kept. Within a shard
/// the entries of one prominence follow the curve, and those at one place on it the order
/// they came in.
fn cut(held: &mut [Held]) -> Vec<(Node, Range<usize>)> {
    held.sort_unstable_by_key(|held| (held.along, held.record));
    let mut shards = Vec::new();
    let mut pending = vec![(Node::ROOT, 0..held.len())];
    while let Some((node, run)) = pending.pop() {
        if run.is_empty() {
            continue;
        }
        if run.len() <= BUDGET || node.zoom >= MAX_DEPTH {
            shards.push((node, run));
            continue;
        }
        let mut start = run.start;
        while start < run.end {
            let child = child_holding(node, held[start].along);
            let length = held[start..run.end]
                .partition_point(|held| child_holding(node, held.along) == child);
            pending.push((child, start..start + length));
            start += length;
        }
    }
    shards
}

/// Where a point lies along the curve that visits the four children of a node one after
/// the other, at every depth down to the deepest: the column and the row of the deepest
/// node holding it, their bits interleaved. Points in one node, of any depth, are
/// neighbours along it.
fn along(point: [f64; 2]) -> u32 {
    let above = Node {
        zoom: MAX_DEPTH - 1,
        x: 0,
        y: 0,
    };
    let deepest = above.child_holding(point);
    (0..u32::from(MAX_DEPTH)).fold(0, |key, bit| {
        key | ((deepest.x >> bit) & 1) << (2 * bit + 1) | ((deepest.y >> bit) & 1) << (2 * bit)
    })
}

/// The child of `node` that holds whatever lies at `along` the curve, which is in `node`.
///
/// What [`Node::child_holding`] answers for the point, read from the curve: a node's column
/// and row are those of the deepest node under it with the low bits dropped, a pair of
/// them to a level, so the pair below the node's own says which of its children.
fn child_holding(node: Node, along: u32) -> Node {
    let pair = along >> (2 * u32::from(MAX_DEPTH - node.zoom - 1));
    Node {
        zoom: node.zoom + 1,
        x: node.x << 1 | (pair >> 1) & 1,
        y: node.y << 1 | pair & 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::Details;
    use crate::entry::Kind;

    fn entry(name: &str, prominence: u8, point: [f64; 2]) -> Entry {
        Entry {
            names: vec![name.to_owned()],
            point,
            kind: Kind::Place,
            prominence,
            locality: None,
            feature: 1,
            details: Details::default(),
        }
    }

    /// The entries as a build holds them, with the records they are kept in.
    fn held(entries: &[Entry]) -> (Vec<Held>, Records) {
        let mut records = Records::default();
        let held = entries
            .iter()
            .map(|entry| Held {
                along: along(entry.point),
                prominence: entry.prominence,
                record: records.push(entry),
            })
            .collect();
        (held, records)
    }

    fn words(entry: &Entry) -> BTreeSet<String> {
        let (held, records) = held(std::slice::from_ref(entry));
        words_of(&[records.get(held[0].record)])
    }

    #[test]
    fn a_record_is_kept_where_its_place_says() {
        // More than a block of them, so some lie past the first.
        let long = "x".repeat(1 << 10);
        let entries: Vec<Entry> = (0..=Records::BLOCK >> 10)
            .map(|i| entry(&format!("Chemin {i} {long}"), 16, [0.0, 0.0]))
            .collect();
        let (held, records) = held(&entries);
        assert!(records.blocks.len() > 1);
        for (entry, held) in entries.iter().zip(&held) {
            assert_eq!(shard::names_of(records.get(held.record)), entry.names);
        }
        // The order of the places is the order the entries came in.
        assert!(held.is_sorted_by_key(|held| held.record));
    }

    #[test]
    fn the_curve_says_what_the_point_does_at_every_depth() {
        for point in [
            [0.0, 0.0],
            [730_000.0, 5_860_000.0],
            [-15_000_000.5, -3_000_000.25],
            [crate::WORLD, -crate::WORLD],
        ] {
            let along = along(point);
            let mut node = Node::ROOT;
            while node.zoom < MAX_DEPTH {
                assert_eq!(child_holding(node, along), node.child_holding(point));
                node = node.child_holding(point);
            }
        }
    }

    #[test]
    fn a_tier_under_budget_is_one_shard() {
        let entries: Vec<Entry> = (0..100)
            .map(|i| entry("a", 1, [f64::from(i) * 1000.0, 0.0]))
            .collect();
        let shards = cut(&mut held(&entries).0);
        assert_eq!(shards.len(), 1);
        assert_eq!(shards[0].0, Node::ROOT);
    }

    #[test]
    fn a_tier_over_budget_is_cut_where_the_entries_are() {
        // Two clusters far apart, each over budget: the root splits, and the halves do not
        // have to split the same number of times.
        let cluster = |at: f64| {
            (0..=BUDGET + 9).map(move |i| {
                let jitter = f64::from(u16::try_from(i % 100).expect("under a hundred"));
                entry("a", 1, [at + jitter, 0.0])
            })
        };
        let entries: Vec<Entry> = cluster(-15_000_000.0)
            .chain(cluster(15_000_000.0))
            .collect();
        let (mut held, _) = held(&entries);
        let shards = cut(&mut held);
        assert!(shards.len() >= 2, "{} shards", shards.len());
        assert!(shards.iter().all(|(node, _)| node.zoom > 0));
        // Nothing is lost in the cutting, and every entry is in the node its shard names.
        let count: usize = shards.iter().map(|(_, run)| run.len()).sum();
        assert_eq!(count, 2 * (BUDGET + 10));
        for (node, run) in shards {
            let above = Node {
                zoom: node.zoom - 1,
                x: 0,
                y: 0,
            };
            for held in &held[run] {
                let entry = &entries[held.record.offset as usize / record_bytes(&entries[0])];
                assert_eq!(above.child_holding(entry.point), node);
            }
        }
    }

    /// What one of these entries takes among the records, all of one name being of one
    /// size: which is how a test finds the entry a record was made from.
    fn record_bytes(entry: &Entry) -> usize {
        let (held, records) = held(std::slice::from_ref(entry));
        4 + records.get(held[0].record).len()
    }

    #[test]
    fn places_are_cut_by_name_and_never_inside_one() {
        // More places called `aarau` than a shard holds, then one more name: the cut falls
        // after the last `aarau`, not among them.
        let mut places: Vec<Entry> = (0..=BUDGET)
            .map(|i| entry("Aarau", 9, [f64::from(u32::try_from(i).unwrap()), 0.0]))
            .collect();
        let mut both = entry("Genève", 8, [0.0, 0.0]);
        both.names.push("Aarburg".to_owned());
        places.push(both);

        let (places, records) = held(&places);
        let places: Vec<Named> = places.into_iter().map(Held::named).collect();
        let shelves = shelve(&places, &records);
        let firsts: Vec<&str> = shelves.iter().map(|(first, _)| first.as_str()).collect();
        assert_eq!(firsts, ["", "aarburg"]);
        assert_eq!(shelves[0].1.len(), BUDGET + 1);
        // A place known by two names is in the shard of each it falls in -- here the one
        // `aarburg` opened, which `geneve` falls in too.
        assert_eq!(shelves[1].1.len(), 1);
        let names = shard::names_of(records.get(shelves[1].1[0].record));
        assert_eq!(names[0], "Genève");
    }

    #[test]
    fn a_landmark_is_in_a_shard_by_the_names_that_fall_in_it() {
        let towns: Vec<Entry> = (0..BUDGET)
            .map(|i| entry("Aarau", 9, [f64::from(u32::try_from(i).unwrap()), 0.0]))
            .collect();
        let mut tower = entry("Tour Eiffel", 6, [0.0, 0.0]);
        tower
            .names
            .extend(["Aaab".to_owned(), "Eiffelturm".to_owned()]);
        let (towns, mut records) = held(&towns);
        let mut places: Vec<Named> = towns.into_iter().map(Held::named).collect();
        places.push(Named {
            prominence: tower.prominence,
            record: records.push(&tower),
            is_landmark: true,
        });

        let (mut file, mut at) = (Vec::new(), 0);
        let written = write_places(&mut file, &mut at, &places, &records).unwrap();
        let names: Vec<Vec<String>> = written
            .iter()
            .map(|(_, stored)| {
                let stored =
                    usize::try_from(stored.start).unwrap()..usize::try_from(stored.end).unwrap();
                let shard = shard::Shard::open(&file[stored], crate::archive::VERSION).unwrap();
                // The most prominent, so the first.
                shard.entry(0).unwrap().names
            })
            .collect();
        assert_eq!(
            names,
            [["Tour Eiffel", "Aaab"], ["Tour Eiffel", "Eiffelturm"]]
        );
    }

    #[test]
    fn a_word_lists_the_shards_it_occurs_in_by_their_position() {
        // Three shards written in an order that is not their keys'.
        let slot = |key| Slot {
            key,
            offset: 0,
            length: 1,
        };
        let mut slots = vec![slot(2), slot(0), slot(1)];
        let names = ["Dieci", "10' Dieci", "Hauptstrasse"];
        let mut occurs: BTreeMap<String, Vec<u32>> = BTreeMap::new();
        for (turn, name) in (0u32..).zip(names) {
            for word in words(&entry(name, 15, [0.0, 0.0])) {
                occurs.entry(word).or_default().push(turn);
            }
        }
        file_in_key_order(&mut slots, &mut occurs);
        assert_eq!(slots, [slot(0), slot(1), slot(2)]);

        let shelves = shelve_words(occurs);
        assert_eq!(shelves.len(), 1);
        let (first, words) = &shelves[0];
        assert_eq!(first, "");
        // Every word of every name, normalized, and each shard once, ascending.
        assert_eq!(words["dieci"], [0, 2]);
        assert_eq!(words["10"], [0]);
        assert_eq!(words["hauptstrasse"], [1]);
    }

    #[test]
    fn entries_at_one_point_stop_at_the_deepest_level() {
        // They can never be separated, so the cut has to give up rather than recurse.
        let entries: Vec<Entry> = (0..=BUDGET).map(|_| entry("a", 1, [0.0, 0.0])).collect();
        let shards = cut(&mut held(&entries).0);
        assert_eq!(shards.len(), 1);
        assert_eq!(shards[0].0.zoom, MAX_DEPTH);
        assert_eq!(shards[0].1.len(), BUDGET + 1);
    }
}
