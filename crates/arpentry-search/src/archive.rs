//! Where a shard lives, and how a query finds the one it needs.
//!
//! The archive is a header, the shards, and a directory of where each one is. Two things
//! decide the addressing, and both come from the numbers in `docs/search.md`.
//!
//! **Tiers, because a gazetteer generalizes like a map.** The zoom the map first writes a
//! name at is also the answer to how prominent that name is, so it decides which tier holds
//! the entry. A prominent name therefore lives in a tier of few, wide shards and a side
//! street in a tier of many, small ones, which is what makes `Tokyo` findable from Lausanne
//! without reading Japan's shard, and `rue du village` resolve to the local one.
//!
//! **A tier decides placement and nothing else.** It once decided reading too: a query read
//! only the tiers its zoom had opened, so a reader at a country was told nothing about a
//! pizzeria under their feet. That gated a cost the shard cache already pays -- the wide
//! tiers are the same few shards for everyone, and the deep ones follow an anchor that
//! barely moves while somebody types -- and it gated it with a cliff, where zoom 11 found
//! nothing and zoom 12 found everything. A query now reads every tier at its anchor and
//! lets prominence and distance order the result, which is the same preference for big
//! things as a slope rather than a step. See `rank`, and `docs/search.md` §4.
//!
//! **Within a tier, an adaptive quadtree rather than a fixed zoom.** Entries cluster far
//! too hard for a grid: over the planet, a fixed grid of one zoom would give hundreds of
//! thousands of shards holding four entries each and one holding a hundred and fifty
//! thousand. So a node splits into its four children only when it exceeds the budget, and
//! depth follows density -- open country stops shallow, a city centre descends.
//!
//! The directory is therefore small: on the order of five thousand shards for the planet,
//! which is twenty-four bytes each and a hundred kilobytes in all. It is read whole when the
//! archive is opened and held, so finding a shard costs no read at all and fetching one
//! costs exactly one. That is why this is a flat sorted array and not the recursive leaf
//! directories a tile archive needs: those exist to address billions of tiles, and paying
//! their round trips to address five thousand shards would be borrowing a solution to a
//! problem this does not have.
//!
//! **And one index cut by name rather than by space: the places.** A reader who types
//! `dieci lausanne` names where they mean, and the query knows that place's name but not
//! where it is -- so looking it up by position is asking the one question the query cannot
//! answer. The tiers cannot help: Switzerland's municipalities are in tier 2, which is cut
//! in space like any other, so from Zürich the shard holding Vevey is one nobody reads. The
//! towns, villages, municipalities and everything larger are therefore written a second
//! time, into shards cut in the order of their keys, and [`Shelves`] finds the one a name
//! falls in the way a dictionary's thumb index does.
//!
//! **And every word a third time, with where it occurs.** A reader in Zermatt typing `dieci`
//! reads the shards at Zermatt, and the nearest Dieci is in Sion. The shards cut in space
//! answer *what is called this near here*; nothing answered *where is anything called
//! this*, so a name that exists was answered with nothing -- the tier gate's cliff again,
//! drawn at a shard's edge instead of at a zoom. So every word of every name is
//! written once more, cut by key like the places, with the shards of the directory it
//! occurs in rather than the entries. One read then says which shards hold a name, and the
//! directory says which of them is nearest. It holds shards and not entries so that it
//! grows with the vocabulary and not with the map: `hauptstrasse` is five thousand entries
//! and a handful of shards.

use arpentry_index::Rect;
use bytemuck::{Pod, Zeroable};

use crate::error::{Error, Result};

/// What the first four bytes of an archive say it is.
pub(crate) const MAGIC: [u8; 4] = *b"ARSG";

/// The format this crate writes and reads. An archive is immutable and its generation is in
/// its name, so this changes only when the layout does.
///
/// Version 2 added the places directory, version 3 the words directory, version 4 an
/// entry's tags, and version 5 its details in their place.
pub(crate) const VERSION: u32 = 5;

/// The oldest format this crate still reads.
///
/// Versions 4 and 5 only append to an entry's record, and a record's end is known, so an
/// archive of version 3 or 4 reads as one whose entries have no details. Reading them lets
/// a reader be deployed ahead of the archive it will read, rather than in the same moment.
const OLDEST: u32 = 3;

/// The fixed head of an archive, read in one go before anything else.
pub(crate) const HEADER: usize = 48;

use crate::WORLD;

/// The first prominence each tier holds. A tier runs from its own zoom to the next one's,
/// and the last runs to the end.
///
/// Four bands of four zooms: the map's own generalization already decides that a country is
/// labelled around zoom 3, a city around 8 and a side street around 16, so these cuts fall
/// between kinds of answer rather than through them.
const TIERS: [u8; 4] = [0, 4, 8, 12];

/// How many tiers an archive has.
#[expect(
    clippy::cast_possible_truncation,
    reason = "four of them, which is the length of the array above"
)]
pub(crate) const TIER_COUNT: u8 = TIERS.len() as u8;

/// The tier that holds an entry of this prominence.
pub(crate) fn tier_of(prominence: u8) -> u8 {
    // The last band that starts at or below it. Band 0 starts at 0, so there is always one.
    TIERS
        .iter()
        .rposition(|&start| start <= prominence)
        .and_then(|found| u8::try_from(found).ok())
        .unwrap_or(0)
}

/// A node of the quadtree: the square it covers, as a tile does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Node {
    pub(crate) zoom: u8,
    pub(crate) x: u32,
    pub(crate) y: u32,
}

/// How deep a tier's quadtree may go.
///
/// Sixteen is past where density stops rising: a shard at that depth covers a few hundred
/// metres of a city centre. A node that is still over budget there keeps its entries rather
/// than splitting forever, which costs one oversized shard somewhere rather than a build
/// that does not terminate.
pub(crate) const MAX_DEPTH: u8 = 16;

impl Node {
    /// The node covering the whole world.
    pub(crate) const ROOT: Self = Self {
        zoom: 0,
        x: 0,
        y: 0,
    };

    /// The child of this node that holds `point`, in Web Mercator metres.
    ///
    /// A point outside the world, which a broken projection can produce, lands on the edge
    /// node rather than out of range: an entry in the wrong shard is found late, an entry
    /// in no shard is never found at all.
    pub(crate) fn child_holding(self, point: [f64; 2]) -> Self {
        let zoom = self.zoom + 1;
        let side = f64::from(1u32 << zoom);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "`as` saturates at both ends and sends NaN to zero, which is the clamp \
                      this wants: a point off the world lands on the edge node rather than \
                      in no node at all"
        )]
        let scale = |v: f64| {
            let cell = (v + WORLD / 2.0) / WORLD * side;
            (cell as u32).min((1u32 << zoom) - 1)
        };
        Self {
            zoom,
            x: scale(point[0]),
            // Web Mercator rows run from the north, so the vertical axis is flipped.
            y: scale(-point[1]),
        }
    }

    /// The key this node has in a directory, with its tier.
    ///
    /// Tier, then zoom, then column, then row, so that the sort the directory is written in
    /// groups a tier together and a node with its descendants -- which is what makes the
    /// binary search in [`Directory::find`] land near the previous one.
    pub(crate) fn key(self, tier: u8) -> u64 {
        u64::from(tier) << 56
            | u64::from(self.zoom) << 48
            | u64::from(self.x) << 24
            | u64::from(self.y)
    }

    /// The node and tier a directory key names: [`key`](Self::key) read backwards.
    fn from_key(key: u64) -> (u8, Self) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "each field is masked to the width `key` wrote it at"
        )]
        let node = Self {
            zoom: (key >> 48) as u8,
            x: ((key >> 24) & 0xff_ffff) as u32,
            y: (key & 0xff_ffff) as u32,
        };
        let tier = (key >> 56) as u8;
        (tier, node)
    }

    /// How far `point` is from the square this node covers, in Web Mercator metres: zero
    /// for a point inside it.
    fn distance(self, point: [f64; 2]) -> f64 {
        let square = self.square();
        let gap = |v: f64, low: f64, high: f64| (low - v).max(v - high).max(0.0);
        let dx = gap(point[0], square.min[0], square.max[0]);
        let dy = gap(point[1], square.min[1], square.max[1]);
        dx.hypot(dy)
    }

    /// The square this node covers, in Web Mercator metres.
    fn square(self) -> Rect {
        let side = WORLD / f64::from(1u32 << self.zoom);
        let west = f64::from(self.x) * side - WORLD / 2.0;
        // Rows run from the north, as in `child_holding`.
        let north = WORLD / 2.0 - f64::from(self.y) * side;
        Rect::new([west, north - side], [west + side, north])
    }
}

/// One line of the directory: which shard, and where its bytes are.
///
/// Three `u64`s rather than a packed record, so the array is read as it lies however it was
/// written and a slot needs no decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct Slot {
    pub(crate) key: u64,
    pub(crate) offset: u64,
    /// The stored length: the shard as it lies, still compressed.
    pub(crate) length: u64,
}

impl Slot {
    /// The bytes of the archive this shard lies in.
    pub(crate) fn stored(self) -> std::ops::Range<u64> {
        self.offset..self.offset + self.length
    }
}

/// The bytes a shard is said to lie in, `None` unless they end by `end`, where the shards do:
/// past here a range is one the archive holds.
fn stored(offset: u64, length: u64, end: u64) -> Option<std::ops::Range<u64>> {
    let stored = offset..offset.checked_add(length)?;
    (stored.end <= end).then_some(stored)
}

/// The size of one slot, which is what the directory's length divides by.
pub(crate) const SLOT: usize = std::mem::size_of::<Slot>();

/// Every shard an archive holds, sorted by key.
///
/// A shard's position in that order is also its name in the words index, whose postings
/// say where a word occurs by listing positions: four bytes rather than a slot's
/// twenty-four, and an ascending run like any other postings list.
#[derive(Debug, Clone)]
pub(crate) struct Directory {
    slots: Vec<Slot>,
}

impl Directory {
    /// The directory of an archive, from the bytes the header pointed at, of shards that end
    /// by `end`.
    pub(crate) fn decode(bytes: &[u8], end: u64) -> Result<Self> {
        let (slots, rest) = bytes.as_chunks::<SLOT>();
        if !rest.is_empty() {
            return Err(Error::Malformed {
                detail: format!("a directory of {} bytes is not whole slots", bytes.len()),
            });
        }
        let slots: Vec<Slot> = slots
            .iter()
            .map(|slot| bytemuck::pod_read_unaligned(slot))
            .collect();
        // What every method here relies on: keys a binary search finds, of nodes the quadtree
        // has.
        let sound = |slot: &Slot| {
            Node::from_key(slot.key).1.zoom <= MAX_DEPTH
                && stored(slot.offset, slot.length, end).is_some()
        };
        if !slots.iter().all(sound) || !slots.is_sorted_by_key(|slot| slot.key) {
            return Err(Error::Malformed {
                detail: "a directory whose shards are out of order or out of place".to_owned(),
            });
        }
        Ok(Self { slots })
    }

    /// The directory as it is written, sorted.
    pub(crate) fn encode(mut slots: Vec<Slot>) -> Vec<u8> {
        slots.sort_unstable_by_key(|slot| slot.key);
        slots.iter().flat_map(bytemuck::bytes_of).copied().collect()
    }

    /// The shard of `tier` that holds `point`, if the tier holds anything at all.
    ///
    /// The leaves of a quadtree partition the square, so the node holding a point is found
    /// by descending from the root and stopping at the first level that is a leaf. Every
    /// path ends at one, because a node is recorded only when it was not split.
    pub(crate) fn find(&self, tier: u8, point: [f64; 2]) -> Option<Slot> {
        let mut node = Node::ROOT;
        loop {
            if let Some(slot) = self.slot(node.key(tier)) {
                return Some(slot);
            }
            if node.zoom >= MAX_DEPTH {
                // Nothing on this path: the tier is empty, or holds nothing near the point.
                return None;
            }
            node = node.child_holding(point);
        }
    }

    /// The shards of `tier` that hold anything within `radius` metres of `point`, nearest
    /// first, at most `limit` of them.
    ///
    /// What [`find`](Self::find) is to a point, this is to a neighbourhood: a place a reader
    /// names has surroundings, and the pizzeria ten kilometres from its centre is as likely
    /// to be across a shard's edge as not. A scan of the whole array rather than a descent,
    /// because a descent needs to know which empty nodes have descendants and a sorted
    /// array of five thousand does not say -- and five thousand comparisons cost less than
    /// the question.
    pub(crate) fn near(&self, tier: u8, point: [f64; 2], radius: f64, limit: usize) -> Vec<Slot> {
        let mut near: Vec<(f64, Slot)> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let (of, node) = Node::from_key(slot.key);
                let distance = node.distance(point);
                (of == tier && distance <= radius).then_some((distance, *slot))
            })
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
        near.into_iter().take(limit).map(|(_, slot)| slot).collect()
    }

    /// The shards of every tier that hold anything within `radius` metres of `point`,
    /// nearest first, each with how far its square is from the point.
    ///
    /// The distance is to the square, not to anything in it, so it is a bound: nothing in
    /// a shard is nearer than its distance says. That is what lets a search for the one
    /// nearest entry stop reading once the next shard is further than what it has found.
    pub(crate) fn within(&self, point: [f64; 2], radius: f64) -> Vec<(f64, Slot)> {
        let mut within: Vec<(f64, Slot)> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let distance = Node::from_key(slot.key).1.distance(point);
                (distance <= radius).then_some((distance, *slot))
            })
            .collect();
        within.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
        within
    }

    /// The shards of every tier whose squares meet `area`, the most prominent tier first
    /// and, within a tier, the nearest the middle of the area first, each with its tier.
    ///
    /// The order a lookup of what is in an area reads them in: every entry of a tier is
    /// more prominent than every entry of the next, so a reader that has what it wants
    /// after one tier need not read the next; and a reader that cannot read every shard of
    /// a tier reads those that hold the middle of what was asked.
    pub(crate) fn meeting(&self, area: Rect) -> Vec<(u8, Slot)> {
        let middle = area.centre();
        let mut meeting: Vec<(u8, f64, Slot)> = self
            .slots
            .iter()
            .filter_map(|slot| {
                let (tier, node) = Node::from_key(slot.key);
                node.square()
                    .intersects(area)
                    .then(|| (tier, node.distance(middle), *slot))
            })
            .collect();
        meeting.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.key.cmp(&b.2.key))
        });
        meeting
            .into_iter()
            .map(|(tier, _, slot)| (tier, slot))
            .collect()
    }

    /// The shards at these positions, nearest `point` first, whatever their tier.
    ///
    /// A position the directory does not have -- which only an archive that is not one
    /// could name -- is skipped rather than refused, as a postings list naming an entry the
    /// shard does not hold is.
    pub(crate) fn nearest(&self, positions: &[u32], point: [f64; 2]) -> Vec<Slot> {
        let mut nearest: Vec<(f64, Slot)> = positions
            .iter()
            .filter_map(|&at| self.slots.get(at as usize))
            .map(|slot| (Node::from_key(slot.key).1.distance(point), *slot))
            .collect();
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.key.cmp(&b.1.key)));
        nearest.into_iter().map(|(_, slot)| slot).collect()
    }

    fn slot(&self, key: u64) -> Option<Slot> {
        let found = self.slots.binary_search_by_key(&key, |slot| slot.key).ok();
        found.map(|at| self.slots[at])
    }

    /// Every shard, in key order: the most prominent tier first.
    pub(crate) fn slots(&self) -> &[Slot] {
        &self.slots
    }

    /// How many shards the archive holds.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }
}

/// How many shards cut by key one key is looked up in.
///
/// A key falls in exactly one shard, but a prefix still being typed can straddle the cut
/// between two -- `la` running from the end of one into the start of the next. Two covers
/// that; a prefix spanning more is one or two letters long, answers with a handful of the
/// most prominent names either way, and narrows by the next keystroke.
const COVERING: usize = 2;

/// The shards of an index cut by key, each by the first key it holds: the places, and the
/// words.
///
/// A thumb index: shard *i* holds every key from its own first key up to the next one's,
/// so a key is found by a binary search over a few hundred strings and fetched in one read.
#[derive(Debug, Clone, Default)]
pub(crate) struct Shelves {
    shelves: Vec<(String, std::ops::Range<u64>)>,
}

impl Shelves {
    /// The one shard that holds `key` exactly, if it is held anywhere; `None` only for an
    /// index with no shards.
    pub(crate) fn holding(&self, key: &str) -> Option<std::ops::Range<u64>> {
        let (_, stored) = self.shelves.get(self.falls_in(key))?;
        Some(stored.clone())
    }

    /// The shards that hold `key` or a key that begins with it, first in key order.
    pub(crate) fn covering(&self, key: &str) -> Vec<std::ops::Range<u64>> {
        self.shelves
            .iter()
            .skip(self.falls_in(key))
            .enumerate()
            // After the shelf holding the key, only those whose first key still begins
            // with it: past them, nothing does.
            .take_while(|(at, (first, _))| *at == 0 || first.starts_with(key))
            .take(COVERING)
            .map(|(_, (_, stored))| stored.clone())
            .collect()
    }

    /// The position of the shelf a key falls in: the last one starting at or before it. A
    /// key before every shelf falls in the first, whose range runs from the start of the
    /// alphabet.
    fn falls_in(&self, key: &str) -> usize {
        self.shelves
            .partition_point(|(first, _)| first.as_str() <= key)
            .saturating_sub(1)
    }

    /// The directory as it is written: for each shard, its offset, its length, and its
    /// first key, in key order.
    pub(crate) fn encode(shelves: &[(String, std::ops::Range<u64>)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (first, stored) in shelves {
            bytes.extend_from_slice(&stored.start.to_le_bytes());
            bytes.extend_from_slice(&(stored.end - stored.start).to_le_bytes());
            bytes.extend_from_slice(&(first.len() as u64).to_le_bytes());
            bytes.extend_from_slice(first.as_bytes());
        }
        bytes
    }

    /// The shelves read back, of shards that end by `end`.
    pub(crate) fn decode(mut bytes: &[u8], end: u64) -> Result<Self> {
        let malformed = || Error::Malformed {
            detail: "a directory by key that ends inside a shelf".to_owned(),
        };
        let number = |bytes: &mut &[u8]| -> Result<u64> {
            let (head, rest) = bytes.split_first_chunk::<8>().ok_or_else(malformed)?;
            *bytes = rest;
            Ok(u64::from_le_bytes(*head))
        };
        let mut shelves = Vec::new();
        while !bytes.is_empty() {
            let offset = number(&mut bytes)?;
            let length = number(&mut bytes)?;
            let size = usize::try_from(number(&mut bytes)?).map_err(|_| malformed())?;
            let (first, rest) = bytes.split_at_checked(size).ok_or_else(malformed)?;
            bytes = rest;
            let first = std::str::from_utf8(first).map_err(|_| Error::Malformed {
                detail: "a shelf whose key is not text".to_owned(),
            })?;
            let stored = stored(offset, length, end).ok_or_else(|| Error::Malformed {
                detail: "a shelf outside the shards".to_owned(),
            })?;
            shelves.push((first.to_owned(), stored));
        }
        if !shelves.is_sorted_by(|a, b| a.0 < b.0) {
            return Err(Error::Malformed {
                detail: "a directory by key out of key order".to_owned(),
            });
        }
        Ok(Self { shelves })
    }

    /// Every shard with the first key it holds, in key order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = &(String, std::ops::Range<u64>)> {
        self.shelves.iter()
    }

    /// How many shards the index holds.
    pub(crate) fn len(&self) -> usize {
        self.shelves.len()
    }
}

/// The head of an archive: what it is, and where its three directories lie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Header {
    /// The format the archive was written in, which says how an entry's record ends.
    pub(crate) version: u32,
    pub(crate) directory: std::ops::Range<u64>,
    /// The places directory, which starts where the first ends.
    pub(crate) places: std::ops::Range<u64>,
    /// The words directory, which starts where the places directory ends, so that opening
    /// the archive reads all three in one go.
    pub(crate) words: std::ops::Range<u64>,
    /// How many entries the archive holds, which no reader needs and every report wants.
    pub(crate) entries: u64,
}

impl Header {
    pub(crate) fn encode(&self) -> [u8; HEADER] {
        let mut bytes = [0u8; HEADER];
        bytes[0..4].copy_from_slice(&MAGIC);
        bytes[4..8].copy_from_slice(&self.version.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.directory.start.to_le_bytes());
        let length = self.directory.end - self.directory.start;
        bytes[16..24].copy_from_slice(&length.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.entries.to_le_bytes());
        let places = self.places.end - self.places.start;
        bytes[32..40].copy_from_slice(&places.to_le_bytes());
        let words = self.words.end - self.words.start;
        bytes[40..48].copy_from_slice(&words.to_le_bytes());
        bytes
    }

    pub(crate) fn decode(bytes: &[u8; HEADER]) -> Result<Self> {
        if bytes[0..4] != MAGIC {
            return Err(Error::NotAnArchive);
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().expect("four bytes"));
        if !(OLDEST..=VERSION).contains(&version) {
            return Err(Error::UnsupportedVersion(version));
        }
        let at = |range: std::ops::Range<usize>| {
            u64::from_le_bytes(bytes[range].try_into().expect("eight bytes"))
        };
        // Each directory starts where the one before ends, so a length that overflows is a
        // header that is not one rather than a directory that wraps round to the start.
        let after = |start: u64, length: u64| {
            start.checked_add(length).ok_or_else(|| Error::Malformed {
                detail: "a directory that runs past the largest offset there is".to_owned(),
            })
        };
        let start = at(8..16);
        let end = after(start, at(16..24))?;
        let places = after(end, at(32..40))?;
        let words = after(places, at(40..48))?;
        Ok(Self {
            version,
            directory: start..end,
            places: end..places,
            words: places..words,
            entries: at(24..32),
        })
    }
}

/// The three directories of an archive, which lie end to end and are read in one go.
#[derive(Debug)]
pub(crate) struct Directories {
    pub(crate) shards: Directory,
    pub(crate) places: Shelves,
    pub(crate) words: Shelves,
}

impl Directories {
    /// The bytes of the archive they lie in, of an archive of `length` bytes.
    pub(crate) fn stored(header: &Header, length: u64) -> Result<std::ops::Range<u64>> {
        let stored = header.directory.start..header.words.end;
        // Asked before any memory is: where they lie is only what the head says.
        if stored.end > length {
            return Err(Error::Malformed {
                detail: "directories past the archive's end".to_owned(),
            });
        }
        Ok(stored)
    }

    /// The directories, from the bytes that lie where [`stored`](Self::stored) said.
    pub(crate) fn decode(header: &Header, bytes: &[u8]) -> Result<Self> {
        let start = header.directory.start;
        let section = |range: &std::ops::Range<u64>| -> Result<&[u8]> {
            let at = |offset: u64| usize::try_from(offset.checked_sub(start)?).ok();
            at(range.start)
                .zip(at(range.end))
                .and_then(|(from, to)| bytes.get(from..to))
                .ok_or_else(|| Error::Malformed {
                    detail: "a directory that lies outside the directories".to_owned(),
                })
        };
        Ok(Self {
            shards: Directory::decode(section(&header.directory)?, start)?,
            places: Shelves::decode(section(&header.places)?, start)?,
            words: Shelves::decode(section(&header.words)?, start)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prominence_chooses_a_tier() {
        assert_eq!(tier_of(0), 0);
        assert_eq!(tier_of(3), 0);
        assert_eq!(tier_of(4), 1);
        assert_eq!(tier_of(11), 2);
        assert_eq!(tier_of(16), 3);
        assert_eq!(tier_of(u8::MAX), 3);
    }

    #[test]
    fn a_child_holds_the_point_it_was_asked_for() {
        // The origin is the corner of the four children of the root.
        assert_eq!(
            Node::ROOT.child_holding([1.0, 1.0]),
            Node {
                zoom: 1,
                x: 1,
                y: 0
            }
        );
        assert_eq!(
            Node::ROOT.child_holding([-1.0, -1.0]),
            Node {
                zoom: 1,
                x: 0,
                y: 1
            }
        );
    }

    #[test]
    fn a_point_outside_the_world_lands_on_the_edge() {
        let far = Node::ROOT.child_holding([WORLD, WORLD]);
        assert_eq!(
            far,
            Node {
                zoom: 1,
                x: 1,
                y: 0
            }
        );
        let nan = Node::ROOT.child_holding([f64::NAN, f64::NAN]);
        assert!(nan.x < 2 && nan.y < 2);
    }

    #[test]
    fn a_header_survives_its_bytes() {
        let header = Header {
            version: VERSION,
            directory: 1024..1096,
            places: 1096..1200,
            words: 1200..1300,
            entries: 7,
        };
        assert_eq!(Header::decode(&header.encode()).unwrap(), header);
    }

    #[test]
    fn a_header_of_the_version_before_is_still_read() {
        let header = Header {
            version: VERSION,
            directory: 1024..1096,
            places: 1096..1200,
            words: 1200..1300,
            entries: 7,
        };
        let mut bytes = header.encode();
        bytes[4..8].copy_from_slice(&OLDEST.to_le_bytes());
        let read = Header::decode(&bytes).unwrap();
        assert_eq!(read.version, OLDEST);
        assert_eq!(read.directory, header.directory);

        bytes[4..8].copy_from_slice(&(OLDEST - 1).to_le_bytes());
        assert!(matches!(
            Header::decode(&bytes),
            Err(Error::UnsupportedVersion(2))
        ));
    }

    #[test]
    fn the_shards_near_a_point_are_the_ones_meeting_its_neighbourhood_nearest_first() {
        // The root split in four: the point sits just inside the north-east quarter, a
        // hundred metres from the edge it shares with the north-west one.
        let slot = |node: Node, offset: u64| Slot {
            key: node.key(3),
            offset,
            length: 1,
        };
        let quarter = |x, y| Node { zoom: 1, x, y };
        let directory = Directory::decode(
            &Directory::encode(vec![
                slot(quarter(0, 0), 1),
                slot(quarter(1, 0), 2),
                slot(quarter(0, 1), 3),
                slot(quarter(1, 1), 4),
            ]),
            100,
        )
        .unwrap();
        let point = [100.0, 1_000.0];

        let offsets = |radius, limit| {
            directory
                .near(3, point, radius, limit)
                .iter()
                .map(|slot| slot.offset)
                .collect::<Vec<_>>()
        };
        // At no distance, only the quarter holding it.
        assert_eq!(offsets(0.0, 4), [2]);
        // Wide enough to cross the near edge, not the far one.
        assert_eq!(offsets(500.0, 4), [2, 1]);
        // Wide enough for all four, nearest first, and cut at the limit.
        assert_eq!(offsets(5_000.0, 4), [2, 1, 4, 3]);
        assert_eq!(offsets(5_000.0, 2), [2, 1]);
        // Another tier's shards are not this one's.
        assert!(directory.near(2, point, 5_000.0, 4).is_empty());
    }

    #[test]
    fn the_shards_at_some_positions_come_nearest_first_whatever_their_tier() {
        let slot = |tier: u8, node: Node, offset: u64| Slot {
            key: node.key(tier),
            offset,
            length: 1,
        };
        let quarter = |x, y| Node { zoom: 1, x, y };
        // In key order, which is the order positions count in: tier 1's root, then the
        // quarters of tier 3.
        let directory = Directory::decode(
            &Directory::encode(vec![
                slot(3, quarter(1, 1), 4),
                slot(1, Node::ROOT, 0),
                slot(3, quarter(0, 0), 1),
                slot(3, quarter(1, 0), 2),
            ]),
            100,
        )
        .unwrap();
        // Just inside the north-east quarter, near the north-west one.
        let point = [100.0, 1_000.0];
        let offsets = |positions: &[u32]| {
            directory
                .nearest(positions, point)
                .iter()
                .map(|slot| slot.offset)
                .collect::<Vec<_>>()
        };
        // The root holds every point, then the quarter holding it, then the one beside it.
        assert_eq!(offsets(&[0, 1, 2]), [0, 2, 1]);
        // Across the near edge before across the far one.
        assert_eq!(offsets(&[3, 1]), [1, 4]);
        // A position past the end is skipped.
        assert_eq!(offsets(&[2, 99]), [2]);
    }

    #[test]
    fn a_name_is_found_in_the_places_shard_its_key_falls_in() {
        let shelves = vec![
            (String::new(), 0..10),
            ("genf".to_owned(), 10..20),
            ("lausanne".to_owned(), 20..30),
            ("lavey".to_owned(), 30..40),
        ];
        let places = Shelves::decode(&Shelves::encode(&shelves), 40).unwrap();
        assert_eq!(places.len(), 4);

        // Each shard by where it starts, which is what a test can read at a glance.
        let starts = |key| {
            places
                .covering(key)
                .iter()
                .map(|stored| stored.start)
                .collect::<Vec<_>>()
        };
        assert_eq!(starts("bern"), [0]);
        assert_eq!(starts("geneve"), [0]);
        assert_eq!(starts("genf"), [10]);
        assert_eq!(starts("lausanne"), [20]);
        // A prefix that straddles a cut reads the shards on both sides of it.
        assert_eq!(starts("la"), [10, 20]);
        assert_eq!(starts("zurich"), [30]);

        // A key typed out is in one shard only, even where the next begins with it.
        assert_eq!(places.holding("la"), Some(10..20));
        assert_eq!(places.holding("lausanne"), Some(20..30));
        assert_eq!(places.holding("bern"), Some(0..10));

        assert!(Shelves::default().covering("bern").is_empty());
        assert!(Shelves::default().holding("bern").is_none());
        assert!(Shelves::decode(&Shelves::encode(&shelves)[..20], 40).is_err());
    }

    #[test]
    fn a_header_that_is_not_one_is_refused() {
        let mut bytes = Header {
            version: VERSION,
            directory: 0..0,
            places: 0..0,
            words: 0..0,
            entries: 0,
        }
        .encode();
        bytes[0] = b'X';
        assert!(matches!(Header::decode(&bytes), Err(Error::NotAnArchive)));

        let mut bytes = Header {
            version: VERSION,
            directory: 0..0,
            places: 0..0,
            words: 0..0,
            entries: 0,
        }
        .encode();
        bytes[4] = 9;
        assert!(matches!(
            Header::decode(&bytes),
            Err(Error::UnsupportedVersion(9))
        ));

        // A directory whose length runs past the largest offset there is.
        let mut bytes = Header {
            version: VERSION,
            directory: 1024..1096,
            places: 1096..1096,
            words: 1096..1096,
            entries: 0,
        }
        .encode();
        bytes[40..48].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(matches!(
            Header::decode(&bytes),
            Err(Error::Malformed { .. })
        ));
    }

    #[test]
    fn the_shard_holding_a_point_is_the_first_leaf_on_its_path() {
        // A root that was split, one of whose children was split again.
        let slot = |node: Node, offset: u64| Slot {
            key: node.key(0),
            offset,
            length: 1,
        };
        let child = Node::ROOT.child_holding([1.0, 1.0]);
        let grandchild = child.child_holding([1.0, 1.0]);
        let other = Node::ROOT.child_holding([-1.0, -1.0]);
        let directory = Directory::decode(
            &Directory::encode(vec![slot(grandchild, 10), slot(other, 20)]),
            100,
        )
        .unwrap();

        assert_eq!(directory.find(0, [1.0, 1.0]).unwrap().offset, 10);
        assert_eq!(directory.find(0, [-1.0, -1.0]).unwrap().offset, 20);
        // A tier nothing was written for holds nothing.
        assert!(directory.find(1, [1.0, 1.0]).is_none());
    }

    #[test]
    fn a_directory_that_is_not_whole_slots_is_refused() {
        assert!(matches!(
            Directory::decode(&[0u8; SLOT + 1], 100),
            Err(Error::Malformed { .. })
        ));
    }

    #[test]
    fn a_directory_that_would_send_a_query_astray_is_refused() {
        let slot = |zoom: u8, x: u32, offset: u64| Slot {
            key: Node { zoom, x, y: 0 }.key(3),
            offset,
            length: 10,
        };
        // As they lie, which `encode` would sort.
        let decode = |slots: &[Slot]| {
            let bytes: Vec<u8> = slots.iter().flat_map(bytemuck::bytes_of).copied().collect();
            Directory::decode(&bytes, 100)
        };
        assert!(decode(&[slot(1, 0, 0), slot(1, 1, 90)]).is_ok());
        // Out of key order, a shard is there and not found.
        assert!(decode(&[slot(1, 1, 0), slot(1, 0, 90)]).is_err());
        // A node deeper than the quadtree goes, which has no square.
        assert!(decode(&[slot(MAX_DEPTH + 1, 0, 0)]).is_err());
        // Bytes past the shards, or past every offset.
        assert!(decode(&[slot(1, 0, 91)]).is_err());
        assert!(decode(&[slot(1, 0, u64::MAX)]).is_err());

        let shelves = Shelves::encode(&[("genf".to_owned(), 10..20)]);
        assert!(Shelves::decode(&shelves, 20).is_ok());
        assert!(Shelves::decode(&shelves, 19).is_err());
    }
}
