//! One shard: everything a query needs, in one range read.
//!
//! ```text
//! names      transducer: normalized full name -> postings offset
//! terms      transducer: normalized token     -> postings offset
//! postings   entry indices, ascending, which is descending by prominence
//! entries    point, kind, prominence, names, locality, feature, details
//! ```
//!
//! Two transducers, because a reader types both ways. `names` answers `bahnhofstr` for
//! *Bahnhofstrasse*; `terms` answers `gare` for *Rue de la Gare*. They also separate two
//! qualities of match that rank differently: a query that is the start of the whole name is
//! a better answer than one that is the start of some word in it.
//!
//! **Entries are stored in ascending prominence, so a postings list is descending by how
//! much its entries matter.** That one decision is what bounds the work per query: the
//! reader takes the first few hundred and stops, and never scores the other five thousand
//! `hauptstrasse`. The build pays for it once so that every query does not.
//!
//! The words index is written in the same layout, keyed by word alone, with postings that
//! name the shards a word occurs in rather than entries; see `archive`.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::ops::Range;
use std::sync::Arc;

use arpentry_index::Rect;
use fst::automaton::{Automaton, Levenshtein, Str};
use fst::{IntoStreamer, Map, MapBuilder, Streamer};

use crate::codec::{put_text, put_varint, take_text, varint};
use crate::details::Details;
use crate::entry::{Entry, Kind};
use crate::error::{Error, Result};
use crate::normalize::{normalize, tokens};
use crate::rank::Match;

use crate::WORLD;

/// The four section lengths a shard begins with.
const HEAD: usize = 16;

/// What leads a record: the point as two cells, the prominence and the kind.
const HEAD_BYTES: usize = 10;

/// How many terms a prefix walk visits before it stops.
///
/// A one-letter prefix matches most of the shard, and the answer a reader reads is the top
/// handful either way. A thousand is where the measurements in `docs/search.md` §3 put the
/// cost of a prefix query still in the microseconds.
const PREFIX_TERMS: usize = 1_000;

/// The shortest prefix a misspelling is looked for in, in letters.
///
/// At one or two letters every word is within one edit of every other, so the pass would
/// answer with the whole shard.
const SHORTEST_FUZZY: usize = 4;

/// The longest word a misspelling is looked for in, in letters.
///
/// Longer than a word of any name, and short enough to cost a millisecond: the automaton
/// takes the square of the letters to build, and is built for every shard asked, so a text
/// of thousands of letters without a space would hold a Worker for seconds.
const LONGEST_FUZZY: usize = 64;

/// How far a candidate list is carried before ranking.
///
/// Lists arrive in descending prominence, so the first few hundred of one are the few
/// hundred most likely to be meant, and cutting there is a choice of which candidates to
/// score rather than a cut through the middle of a ranking.
pub(crate) const CANDIDATES: usize = 400;

/// What a query found in one shard: which entry, and how well it matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) index: u32,
    pub(crate) quality: Match,
}

/// A query, normalized once and split the way the two transducers are asked.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    /// The whole query as one key, which is what `names` is asked for.
    pub(crate) key: String,
    /// Every word but the last, each of which must match a term exactly.
    pub(crate) complete: Vec<String>,
    /// The last word, read as a prefix because the reader is still typing it.
    pub(crate) last: String,
}

impl Asked {
    /// What a reader typed, as the transducers are asked for it, or `None` when they typed
    /// nothing a name could be keyed by.
    ///
    /// A query is read by `reading`, which splits it before asking; this is the whole of
    /// one phrase, which is what a test of a shard asks.
    #[cfg(test)]
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let key = normalize(text);
        Self::words(&tokens(&key).collect::<Vec<_>>())
    }

    /// Words already normalized -- a run of those a query split into -- as they are asked
    /// for, or `None` for no words at all.
    pub(crate) fn words(words: &[&str]) -> Option<Self> {
        let (last, complete) = words.split_last()?;
        Some(Self {
            key: words.join(" "),
            complete: complete.iter().map(|word| (*word).to_owned()).collect(),
            last: (*last).to_owned(),
        })
    }
}

/// A run of a shard's bytes.
///
/// A handle on the whole rather than a copy of a part, so that a transducer reads the bytes
/// where the shard was inflated. A shard is inflated once and asked several things; copying
/// each section out would be two more megabytes in an isolate that has a hundred and
/// twenty-eight.
#[derive(Debug, Clone)]
struct Section {
    whole: Arc<[u8]>,
    range: Range<usize>,
}

impl AsRef<[u8]> for Section {
    fn as_ref(&self) -> &[u8] {
        &self.whole[self.range.clone()]
    }
}

/// A shard, inflated and opened.
#[derive(Debug)]
pub(crate) struct Shard {
    /// The archive's format, which says how a record ends.
    version: u32,
    names: Map<Section>,
    terms: Map<Section>,
    whole: Arc<[u8]>,
    postings: Range<usize>,
    entries: Range<usize>,
}

impl Shard {
    /// Opens a shard from its stored bytes, written in the archive format `version`.
    pub(crate) fn open(stored: &[u8], version: u32) -> Result<Self> {
        let mut inflated = Vec::new();
        flate2::read::GzDecoder::new(stored).read_to_end(&mut inflated)?;
        let whole: Arc<[u8]> = Arc::from(inflated);
        if whole.len() < HEAD {
            return Err(Error::Malformed {
                detail: format!("a shard of {} bytes has no head", whole.len()),
            });
        }
        let length = |at: usize| {
            u32::from_le_bytes(whole[at..at + 4].try_into().expect("four bytes")) as usize
        };
        // Four lengths laid end to end from the end of the head.
        let mut at = HEAD;
        let mut section = |bytes: usize| -> Result<Range<usize>> {
            let end = at.checked_add(bytes).filter(|end| *end <= whole.len());
            let end = end.ok_or_else(|| Error::Malformed {
                detail: format!("a shard section of {bytes} bytes runs past its end"),
            })?;
            let range = at..end;
            at = end;
            Ok(range)
        };
        let names = section(length(0))?;
        let terms = section(length(4))?;
        let postings = section(length(8))?;
        let entries = section(length(12))?;
        let map = |range: Range<usize>| {
            Map::new(Section {
                whole: Arc::clone(&whole),
                range,
            })
        };
        Ok(Self {
            version,
            names: map(names)?,
            terms: map(terms)?,
            whole: Arc::clone(&whole),
            postings,
            entries,
        })
    }

    /// What keeping the shard costs, in bytes: all of it, inflated, which its transducers,
    /// postings and records are read from in place.
    pub(crate) fn size(&self) -> usize {
        self.whole.len()
    }

    /// Every entry of this shard that answers the query, best match first within each
    /// quality, at most [`CANDIDATES`] of them.
    ///
    /// Four passes, in falling order of how well they answer, and an entry keeps the best
    /// quality it was found with. The fuzzy pass runs only when the ones before it found
    /// little, since it is the one that costs milliseconds rather than microseconds.
    pub(crate) fn find(&self, asked: &Asked) -> Vec<Found> {
        // The whole query against the whole name: exact, then as a prefix of it.
        let mut found = Candidates::default();
        if let Some(offset) = self.names.get(&asked.key) {
            found.add(&self.postings(offset), Match::Exact);
        }
        found.add(
            &self.walk(&self.names, Str::new(&asked.key).starts_with()),
            Match::Name,
        );

        // The query as words: every complete one exactly, the last as a prefix.
        let required: Vec<Vec<u32>> = asked.complete.iter().map(|word| self.term(word)).collect();
        found.add(
            &intersect(&required, self.terms_from(&asked.last)),
            Match::Term,
        );

        // A misspelling, tried only when the passes that cost microseconds found little.
        if found.len() < CANDIDATES / 4
            && (SHORTEST_FUZZY..=LONGEST_FUZZY).contains(&asked.last.chars().count())
            && let Ok(automaton) = Levenshtein::new(&asked.last, 1)
        {
            let near = self.walk(&self.terms, automaton);
            found.add(&intersect(&required, near), Match::Fuzzy);
        }

        found.take()
    }

    /// The entry at `index`, or `None` when the shard does not hold one there.
    pub(crate) fn entry(&self, index: u32) -> Option<Entry> {
        decode_entry(self.records()?.get(index as usize)?, self.version)
    }

    /// The entry of `kind` nearest `point` and no further than `radius`, with how far it
    /// is, or `None` when the shard holds none that close.
    ///
    /// Every entry is looked at, since a shard is cut in space but not ordered in it; the
    /// point and the kind lead each record, so looking costs ten bytes and no decoding,
    /// and a shard of fifty thousand entries is scanned in well under a millisecond.
    pub(crate) fn nearest(&self, point: [f64; 2], radius: f64, kind: Kind) -> Option<(f64, u32)> {
        self.heads()
            .filter(|head| head.kind == kind)
            .map(|head| (head.distance(point), head.index))
            .filter(|&(distance, _)| distance <= radius)
            // The first of several equally near, as the records run.
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// The entry nearest `point` and no further than `radius` that goes by `key` -- a
    /// normalized name, among any of its names -- with how far it is.
    ///
    /// How a feature the map draws finds its entry. The tiles carry a feature's name, not
    /// its identifier, and a name is what the builder merged entries by, so a name and
    /// where it is drawn pick out one entry. The point is read before the names, since it
    /// costs ten bytes and the names a decode, so only the few entries that near are
    /// decoded.
    pub(crate) fn named(&self, key: &str, point: [f64; 2], radius: f64) -> Option<(f64, u32)> {
        let mut nearest: Option<(f64, u32)> = None;
        for head in self.heads() {
            let distance = head.distance(point);
            if distance > radius || nearest.is_some_and(|(best, _)| distance >= best) {
                continue;
            }
            let called = decode_entry(head.record, self.version)
                .is_some_and(|entry| entry.names.iter().any(|name| normalize(name) == key));
            if called {
                nearest = Some((distance, head.index));
            }
        }
        nearest
    }

    /// Every entry of one of `kinds` no further than `radius` from `point`, with how far
    /// it is, in the order the records run. Read from the heads alone, as
    /// [`nearest`](Self::nearest) is, so a caller decodes only the entries it keeps.
    pub(crate) fn within(&self, point: [f64; 2], radius: f64, kinds: &[Kind]) -> Vec<(f64, u32)> {
        self.heads()
            .filter(|head| kinds.contains(&head.kind))
            .map(|head| (head.distance(point), head.index))
            .filter(|&(distance, _)| distance <= radius)
            .collect()
    }

    /// Every entry of one of `kinds` inside `area`, with its prominence and its point, in
    /// the order the records run. Read from the heads alone, as [`within`](Self::within)
    /// is.
    pub(crate) fn inside(&self, area: Rect, kinds: &[Kind]) -> Vec<(u8, [f64; 2], u32)> {
        self.heads()
            .filter(|head| kinds.contains(&head.kind) && area.contains(Rect::point(head.point)))
            .map(|head| (head.prominence, head.point, head.index))
            .collect()
    }

    /// Every record with what leads it: its point and its kind, which a lookup in space
    /// reads without decoding a name. A record too short to lead with them is skipped, as
    /// a record that does not decode is.
    pub(crate) fn heads(&self) -> impl Iterator<Item = Head<'_>> {
        self.records().into_iter().flat_map(|records| {
            (0..records.len()).filter_map(move |index| {
                let record = records.get(index)?;
                let head = record.first_chunk::<HEAD_BYTES>()?;
                let x = metres(i32::from_le_bytes([head[0], head[1], head[2], head[3]]));
                let y = metres(i32::from_le_bytes([head[4], head[5], head[6], head[7]]));
                Some(Head {
                    index: u32::try_from(index).ok()?,
                    point: [x, y],
                    prominence: head[8],
                    kind: Kind::from_byte(head[9]),
                    record,
                })
            })
        })
    }

    /// The entries section as the records it holds, or `None` for one too short to be one.
    fn records(&self) -> Option<Records<'_>> {
        let bytes = &self.whole[self.entries.clone()];
        let count = u32::from_le_bytes(bytes.first_chunk::<4>().copied()?) as usize;
        // The offsets table: one more than the count, so a record is the span between two.
        let offsets = bytes.get(4..4 + (count + 1) * 4)?;
        let records = bytes.get(4 + (count + 1) * 4..)?;
        Some(Records { offsets, records })
    }

    fn postings(&self, offset: u64) -> Vec<u32> {
        let bytes = &self.whole[self.postings.clone()];
        let Ok(offset) = usize::try_from(offset) else {
            return Vec::new();
        };
        let Some(mut at) = bytes.get(offset..) else {
            return Vec::new();
        };
        let Some(count) = varint(&mut at) else {
            return Vec::new();
        };
        // Deltas of an ascending run, so each is the step from the one before.
        let room = usize::try_from(count.min(CANDIDATES as u64 * 16)).unwrap_or(0);
        let mut list = Vec::with_capacity(room);
        let mut index: u32 = 0;
        for _ in 0..count {
            let step = varint(&mut at).and_then(|step| u32::try_from(step).ok());
            let Some(next) = step.and_then(|step| index.checked_add(step)) else {
                break;
            };
            index = next;
            list.push(index);
        }
        list
    }

    /// The postings of `word` among the terms, exactly.
    pub(crate) fn term(&self, word: &str) -> Vec<u32> {
        self.terms
            .get(word)
            .map_or_else(Vec::new, |offset| self.postings(offset))
    }

    /// The postings of every term beginning with `prefix`, as one ascending run.
    pub(crate) fn terms_from(&self, prefix: &str) -> Vec<u32> {
        self.walk(&self.terms, Str::new(prefix).starts_with())
    }

    /// Every entry the automaton reaches, as one ascending run.
    fn walk<A: Automaton>(&self, map: &Map<Section>, automaton: A) -> Vec<u32> {
        let mut stream = map.search(automaton).into_stream();
        let mut lists = Vec::new();
        let mut terms = 0;
        while let Some((_, offset)) = stream.next() {
            lists.push(self.postings(offset));
            terms += 1;
            if terms >= PREFIX_TERMS {
                break;
            }
        }
        union(lists)
    }
}

/// The records of an entries section, found by index through its offsets table.
#[derive(Clone, Copy)]
struct Records<'a> {
    offsets: &'a [u8],
    records: &'a [u8],
}

/// A record as a lookup in space sees it, before anything in it is decoded.
pub(crate) struct Head<'a> {
    pub(crate) index: u32,
    /// In Web Mercator metres.
    point: [f64; 2],
    pub(crate) prominence: u8,
    pub(crate) kind: Kind,
    pub(crate) record: &'a [u8],
}

impl Head<'_> {
    fn distance(&self, point: [f64; 2]) -> f64 {
        (self.point[0] - point[0]).hypot(self.point[1] - point[1])
    }
}

impl<'a> Records<'a> {
    fn len(&self) -> usize {
        (self.offsets.len() / 4).saturating_sub(1)
    }

    /// The record at `index`, or `None` for an index past the end or a table that points
    /// outside the records.
    fn get(&self, index: usize) -> Option<&'a [u8]> {
        let at = |slot: usize| {
            let bytes = self.offsets.get(slot * 4..slot * 4 + 4)?;
            Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
        };
        if index >= self.len() {
            return None;
        }
        self.records.get(at(index)?..at(index + 1)?)
    }
}

/// The best quality each entry was found with, in ascending index, which is the order the
/// postings lists already run in.
#[derive(Debug, Default)]
struct Candidates {
    // Small and touched a few times per query, so a sorted vector beats a hash map: it is
    // one allocation, and it is already in the order the answer is cut from.
    found: Vec<Found>,
}

impl Candidates {
    fn add(&mut self, indices: &[u32], quality: Match) {
        for &index in indices.iter().take(CANDIDATES) {
            match self.found.binary_search_by_key(&index, |found| found.index) {
                // An entry found twice keeps the better quality, and the passes run in
                // falling order, so the first one to find it is the one that wins.
                Ok(_) => {}
                Err(at) => self.found.insert(at, Found { index, quality }),
            }
        }
    }

    fn len(&self) -> usize {
        self.found.len()
    }

    fn take(self) -> Vec<Found> {
        self.found
    }
}

/// The entries every list holds, as one ascending run.
///
/// An empty `required` is no constraint, so `last` passes through: a one-word query has no
/// complete words to meet.
pub(crate) fn intersect(required: &[Vec<u32>], last: Vec<u32>) -> Vec<u32> {
    let mut kept = last;
    for list in required {
        // Both runs ascend, so membership is a walk rather than a search.
        let mut at = 0;
        kept.retain(|index| {
            while at < list.len() && list[at] < *index {
                at += 1;
            }
            at < list.len() && list[at] == *index
        });
        if kept.is_empty() {
            break;
        }
    }
    kept
}

/// Several ascending runs as one, without repeats.
pub(crate) fn union(mut lists: Vec<Vec<u32>>) -> Vec<u32> {
    match lists.len() {
        0 => Vec::new(),
        1 => lists.pop().unwrap_or_default(),
        _ => {
            let mut all: Vec<u32> = lists.concat();
            all.sort_unstable();
            all.dedup();
            all
        }
    }
}

/// Writes the shard holding these entries, each given as its record.
///
/// Records rather than entries, because a record is what the shard stores and all the
/// builder keeps of an entry: the names that key it are read back out of it. They arrive
/// in the order they will be stored, which is ascending prominence, and their indices are
/// their positions in it.
pub(crate) fn write(records: &[&[u8]]) -> Result<Vec<u8>> {
    // Every name keys its entry, and every word of every name keys it too.
    let mut names: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let mut terms: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    for (index, record) in records.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| Error::Malformed {
            detail: "a shard of more than four billion entries".to_owned(),
        })?;
        for name in names_of(record) {
            let key = normalize(name);
            if key.is_empty() {
                continue;
            }
            for word in tokens(&key) {
                terms.entry(word.to_owned()).or_default().push(index);
            }
            names.entry(key).or_default().push(index);
        }
    }
    assemble(names, terms, &write_entries(records))
}

/// The shard holding these entries in the order given, for a test that has entries and no
/// builder to turn them into records.
#[cfg(test)]
pub(crate) fn written(entries: &[Entry]) -> Vec<u8> {
    let records: Vec<Vec<u8>> = entries
        .iter()
        .map(|entry| {
            let mut record = Vec::new();
            put_record(&mut record, entry);
            record
        })
        .collect();
    let records: Vec<&[u8]> = records.iter().map(Vec::as_slice).collect();
    write(&records).expect("a shard")
}

/// Writes a shard of the words index: every word a run of the archive's names is written
/// with, and the shards it occurs in.
///
/// The same layout as a shard of entries, with its postings naming shards by their place in
/// the directory rather than entries by theirs, and with neither names nor entries: a word
/// is all a lookup of where a name occurs needs, and a name is found by its words.
pub(crate) fn write_words(words: BTreeMap<String, Vec<u32>>) -> Result<Vec<u8>> {
    assemble(BTreeMap::new(), words, &write_entries(&[]))
}

/// The four sections, laid end to end behind their lengths and compressed.
fn assemble(
    mut names: BTreeMap<String, Vec<u32>>,
    mut terms: BTreeMap<String, Vec<u32>>,
    entries: &[u8],
) -> Result<Vec<u8>> {
    // One blob for both transducers' lists, each keyed by where its list begins. A
    // `BTreeMap` iterates in order, which is the order a transducer has to be built in.
    let mut postings = Vec::new();
    let transducer =
        |keys: &mut BTreeMap<String, Vec<u32>>, postings: &mut Vec<u8>| -> Result<Vec<u8>> {
            let mut builder = MapBuilder::memory();
            for (key, list) in keys.iter_mut() {
                builder.insert(key, place(list, postings))?;
            }
            Ok(builder.into_inner()?)
        };
    let names = transducer(&mut names, &mut postings)?;
    let terms = transducer(&mut terms, &mut postings)?;

    let sections: [&[u8]; 4] = [&names, &terms, &postings, entries];
    let mut shard = Vec::with_capacity(HEAD + sections.iter().map(|s| s.len()).sum::<usize>());
    for section in sections {
        let length = u32::try_from(section.len()).map_err(|_| Error::Malformed {
            detail: "a shard section of more than four gigabytes".to_owned(),
        })?;
        shard.extend_from_slice(&length.to_le_bytes());
    }
    for section in sections {
        shard.extend_from_slice(section);
    }

    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&shard)?;
    Ok(encoder.finish()?)
}

/// Writes one postings list into the blob and answers where it begins.
///
/// Indices ascend, so each is written as the step from the one before: a shard's worth of
/// them are small numbers, and a small number is one byte.
fn place(list: &mut Vec<u32>, postings: &mut Vec<u8>) -> u64 {
    list.dedup();
    let at = postings.len() as u64;
    put_varint(postings, list.len() as u64);
    let mut previous = 0u32;
    for &index in list.iter() {
        put_varint(postings, u64::from(index - previous));
        previous = index;
    }
    at
}

/// The entries section: how many, where each record begins, then the records.
///
/// An offsets table rather than a scan, because postings name an entry by its index and a
/// query reads a few hundred of them out of order.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a shard holds far fewer than four billion entries and bytes; `write` refuses more"
)]
fn write_entries(records: &[&[u8]]) -> Vec<u8> {
    let bytes: usize = records.iter().map(|record| record.len()).sum();
    let mut section = Vec::with_capacity(4 + (records.len() + 1) * 4 + bytes);
    section.extend_from_slice(&(records.len() as u32).to_le_bytes());
    let mut offset = 0usize;
    for record in records {
        section.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += record.len();
    }
    section.extend_from_slice(&(offset as u32).to_le_bytes());
    for record in records {
        section.extend_from_slice(record);
    }
    section
}

/// Writes the record of an entry: the entry as a shard stores it.
///
/// What leads it is what is read without decoding the rest: the point, the prominence and
/// the kind, which are a lookup in space ([`Shard::heads`]) and all the builder sorts and
/// cuts by.
pub(crate) fn put_record(out: &mut Vec<u8>, entry: &Entry) {
    out.extend_from_slice(&cell(entry.point[0]).to_le_bytes());
    out.extend_from_slice(&cell(entry.point[1]).to_le_bytes());
    out.push(entry.prominence);
    out.push(entry.kind as u8);
    let mut details = Vec::new();
    entry.details.encode(&mut details);
    Named {
        feature: entry.feature,
        locality: entry.locality.as_deref().unwrap_or(""),
        names: entry.names.iter().map(String::as_str).collect(),
        details: &details,
    }
    .write(out);
}

/// What follows a record's head: the feature, the locality and the names, and the bytes
/// left after them, which are the details.
struct Named<'a> {
    feature: u64,
    locality: &'a str,
    names: Vec<&'a str>,
    details: &'a [u8],
}

impl<'a> Named<'a> {
    fn write(&self, out: &mut Vec<u8>) {
        put_varint(out, self.feature);
        put_text(out, self.locality);
        put_varint(out, self.names.len() as u64);
        for name in &self.names {
            put_text(out, name);
        }
        out.extend_from_slice(self.details);
    }

    /// Reads them from a record past its ten leading bytes, or `None` for one cut short.
    fn read(mut record: &'a [u8]) -> Option<Self> {
        let feature = varint(&mut record)?;
        let locality = take_text(&mut record)?;
        let count = varint(&mut record)?;
        let mut names = Vec::with_capacity(count.min(64) as usize);
        for _ in 0..count {
            names.push(take_text(&mut record)?);
        }
        Some(Self {
            feature,
            locality,
            names,
            details: record,
        })
    }
}

/// The record again with its canonical name and, of its others, those to `keep`.
pub(crate) fn with_names(record: &[u8], keep: impl Fn(&str) -> bool) -> Vec<u8> {
    let (head, rest) = record.split_at(HEAD_BYTES.min(record.len()));
    let Some(mut named) = Named::read(rest) else {
        return record.to_vec();
    };
    let mut at = 0;
    named.names.retain(|name| {
        at += 1;
        at == 1 || keep(name)
    });
    let mut out = head.to_vec();
    named.write(&mut out);
    out
}

/// The names a record holds, the canonical one first, or none for a record that does not
/// decode.
pub(crate) fn names_of(record: &[u8]) -> Vec<&str> {
    record
        .get(HEAD_BYTES..)
        .and_then(Named::read)
        .map_or_else(Vec::new, |named| named.names)
}

/// The entry a record holds, as the archive format `version` wrote it.
fn decode_entry(record: &[u8], version: u32) -> Option<Entry> {
    let (head, rest) = record.split_first_chunk::<HEAD_BYTES>()?;
    let x = i32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let y = i32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let named = Named::read(rest)?;
    // Details run to the record's end, which the offsets table makes exact. Version 3
    // wrote nothing after the names and version 4 the source's tags, which only the
    // builder knew how to read; both read as an entry with nothing to show until the
    // archive is rebuilt, so a reader can be deployed ahead of the archive it will read.
    let details = if version >= 5 {
        Details::decode(named.details)
    } else {
        Details::default()
    };
    Some(Entry {
        names: named.names.into_iter().map(str::to_owned).collect(),
        point: [metres(x), metres(y)],
        kind: Kind::from_byte(head[9]),
        prominence: head[8],
        locality: (!named.locality.is_empty()).then(|| named.locality.to_owned()),
        feature: named.feature,
        details,
    })
}

/// A coordinate as a grid cell: a 32-bit integer across the width of the world, about a
/// centimetre, which is finer than any label point is meant.
#[expect(
    clippy::cast_possible_truncation,
    reason = "`as` saturates at the ends and sends NaN to zero, so a broken projection stores \
              a point on the edge of the world rather than one that will not decode"
)]
fn cell(metres: f64) -> i32 {
    // The nearest, so that a point read back out of a shard is written as the cell it was.
    let cells = (metres / WORLD * 4_294_967_296.0).round();
    cells as i32
}

fn metres(cell: i32) -> f64 {
    f64::from(cell) / 4_294_967_296.0 * WORLD
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(names: &[&str], prominence: u8, feature: u64) -> Entry {
        Entry {
            names: names.iter().map(|name| (*name).to_owned()).collect(),
            point: [1000.0, -2000.0],
            kind: Kind::Street,
            prominence,
            locality: Some("Wädenswil".to_owned()),
            feature,
            details: Details::default(),
        }
    }

    fn shard(entries: &[Entry]) -> Shard {
        Shard::open(&written(entries), crate::archive::VERSION).unwrap()
    }

    #[test]
    fn an_entry_survives_the_shard() {
        let entries = [entry(&["Bahnhofstrasse"], 16, 42)];
        let read = shard(&entries).entry(0).unwrap();
        assert_eq!(read.names, entries[0].names);
        assert_eq!(read.kind, entries[0].kind);
        assert_eq!(read.prominence, entries[0].prominence);
        assert_eq!(read.locality, entries[0].locality);
        assert_eq!(read.feature, entries[0].feature);
        // The grid is about a centimetre, so a metre is exact enough to compare.
        assert!((read.point[0] - 1000.0).abs() < 0.01);
        assert!((read.point[1] + 2000.0).abs() < 0.01);
    }

    #[test]
    fn a_point_read_back_is_written_as_the_cell_it_was() {
        for at in (i32::MIN..=i32::MAX).step_by(1_000_003) {
            assert_eq!(cell(metres(at)), at);
        }
    }

    #[test]
    fn an_entrys_details_survive_the_shard() {
        let mut cafe = entry(&["Café du Marché"], 15, 7);
        cafe.details = Details {
            website: Some("https://marche.ch".to_owned()),
            phones: vec!["+41 21 000 00 00".to_owned()],
            ..Details::default()
        };
        let entries = [entry(&["Bahnhofstrasse"], 14, 1), cafe];
        let shard = shard(&entries);
        assert_eq!(shard.entry(1).unwrap().details, entries[1].details);
        // The entry before it, which had none, still reads as having none.
        assert!(shard.entry(0).unwrap().details.is_empty());
    }

    #[test]
    fn a_name_and_where_it_is_drawn_find_the_entry() {
        let mut far = entry(&["Coop"], 15, 2);
        far.point = [3000.0, -2000.0];
        let shard = shard(&[
            entry(&["Coop", "Coop Genossenschaft"], 15, 1),
            far,
            entry(&["Café de Grancy"], 15, 3),
        ]);
        let at = [1000.0, -2000.0];
        // By any of its names, as the map writes it; the Coop 2 km away is not this one.
        assert_eq!(shard.named("coop", at, 100.0).map(|(_, i)| i), Some(0));
        assert_eq!(
            shard
                .named("coop genossenschaft", at, 100.0)
                .map(|(_, i)| i),
            Some(0)
        );
        assert_eq!(
            shard
                .named("coop", [3000.0, -2000.0], 100.0)
                .map(|(_, i)| i),
            Some(1)
        );
        // A name nothing near goes by.
        assert!(shard.named("migros", at, 100.0).is_none());
    }

    #[test]
    fn a_record_of_an_older_version_reads_as_an_entry_with_no_details() {
        // Written field by field as version 3 wrote it -- everything up to the names --
        // and then as version 4 did, with the source's tags after them.
        let mut record = Vec::new();
        record.extend_from_slice(&cell(1000.0).to_le_bytes());
        record.extend_from_slice(&cell(-2000.0).to_le_bytes());
        record.extend_from_slice(&[16, Kind::Street as u8]);
        put_varint(&mut record, 42);
        put_text(&mut record, "Wädenswil");
        put_varint(&mut record, 1);
        put_text(&mut record, "Bahnhofstrasse");
        let version_3 = record.clone();
        put_varint(&mut record, 1);
        put_text(&mut record, "website");
        put_text(&mut record, "https://waedenswil.ch");

        for (record, version) in [(version_3, 3), (record, 4)] {
            let read = decode_entry(&record, version).unwrap();
            assert_eq!(read.names, ["Bahnhofstrasse"]);
            assert_eq!(read.feature, 42);
            assert!(read.details.is_empty());
        }
    }

    #[test]
    fn an_index_the_shard_does_not_hold_is_none() {
        assert!(shard(&[entry(&["a"], 1, 1)]).entry(1).is_none());
    }

    #[test]
    fn a_prefix_of_the_whole_name_beats_a_prefix_of_a_word() {
        let entries = [
            entry(&["Bahnhofstrasse"], 14, 1),
            entry(&["Rue de la Gare"], 15, 2),
        ];
        let shard = shard(&entries);

        let found = shard.find(&Asked::parse("bahnhofstr").unwrap());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].index, 0);
        assert_eq!(found[0].quality, Match::Name);

        // `gare` is a word of the second name but not the start of it.
        let found = shard.find(&Asked::parse("gare").unwrap());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].index, 1);
        assert_eq!(found[0].quality, Match::Term);
    }

    #[test]
    fn the_whole_name_typed_out_is_an_exact_match() {
        let found = shard(&[entry(&["Genève"], 8, 1)]).find(&Asked::parse("geneve").unwrap());
        assert_eq!(found[0].quality, Match::Exact);
        // And the accented spelling is the same key.
        let found = shard(&[entry(&["Genève"], 8, 1)]).find(&Asked::parse("GENÈVE").unwrap());
        assert_eq!(found[0].quality, Match::Exact);
    }

    #[test]
    fn every_name_keys_the_same_entry() {
        let shard = shard(&[entry(&["Genève", "Genf", "Ginevra"], 8, 1)]);
        for typed in ["geneve", "genf", "ginevra"] {
            let found = shard.find(&Asked::parse(typed).unwrap());
            assert_eq!(found.len(), 1, "{typed}");
            assert_eq!(found[0].index, 0);
        }
    }

    #[test]
    fn every_word_of_a_query_has_to_match() {
        let entries = [
            entry(&["Rue de la Gare"], 15, 1),
            entry(&["Rue du Village"], 15, 2),
        ];
        let shard = shard(&entries);
        let found = shard.find(&Asked::parse("rue ga").unwrap());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].index, 0);

        // A word in neither name answers with neither, however common the others are.
        assert!(
            shard
                .find(&Asked::parse("rue de la poste").unwrap())
                .is_empty()
        );
    }

    #[test]
    fn a_misspelling_is_answered_when_nothing_else_is() {
        let shard = shard(&[entry(&["Matterhorn"], 10, 1)]);
        let found = shard.find(&Asked::parse("matterhorm").unwrap());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].quality, Match::Fuzzy);

        // Two edits away is not this pass's business.
        assert!(shard.find(&Asked::parse("matterhirm").unwrap()).is_empty());
    }

    #[test]
    fn a_word_too_short_to_misspell_is_too_short_in_any_script() {
        // Letters are counted and not bytes: the three of each word here are three bytes,
        // six and nine.
        let shard = shard(&[
            entry(&["Aar"], 8, 1),
            entry(&["Ар"], 8, 2),
            entry(&["北海"], 8, 3),
        ]);
        for typed in ["aaa", "аар", "北北海"] {
            assert!(shard.find(&Asked::parse(typed).unwrap()).is_empty());
        }
        assert_eq!(
            shard.find(&Asked::parse("aaar").unwrap())[0].quality,
            Match::Fuzzy
        );
    }

    #[test]
    fn a_word_no_name_has_is_not_taken_for_a_misspelling() {
        let long = "a".repeat(LONGEST_FUZZY);
        let shard = shard(&[entry(&[&long], 8, 1)]);
        let quality = |typed: &str| {
            let found = shard.find(&Asked::parse(typed).unwrap());
            found.first().map(|found| found.quality)
        };
        assert_eq!(quality(&long), Some(Match::Exact));
        assert_eq!(quality(&long.replacen('a', "b", 1)), Some(Match::Fuzzy));
        assert_eq!(quality(&format!("{long}b")), None);
    }

    #[test]
    fn a_words_shard_answers_where_a_word_occurs() {
        let words = BTreeMap::from([
            ("dieci".to_owned(), vec![3, 7]),
            ("dorf".to_owned(), vec![1]),
            ("dorfstrasse".to_owned(), vec![1, 7]),
        ]);
        let shard = Shard::open(&write_words(words).unwrap(), crate::archive::VERSION).unwrap();
        assert_eq!(shard.term("dieci"), [3, 7]);
        assert!(shard.term("die").is_empty());
        assert_eq!(shard.terms_from("d"), [1, 3, 7]);
        assert_eq!(shard.terms_from("dorf"), [1, 7]);
        // Its postings name shards, and it holds no entries for them to be mistaken for.
        assert!(shard.entry(0).is_none());
    }

    #[test]
    fn a_shard_that_is_not_one_is_refused() {
        assert!(Shard::open(b"not a shard", crate::archive::VERSION).is_err());
    }

    #[test]
    fn runs_meet_and_join() {
        assert_eq!(intersect(&[vec![1, 2, 3], vec![2, 3, 4]], vec![2, 5]), [2]);
        assert_eq!(intersect(&[], vec![2, 5]), [2, 5]);
        assert_eq!(union(vec![vec![1, 3], vec![2, 3]]), [1, 2, 3]);
        assert_eq!(union(vec![]), []);
    }
}
