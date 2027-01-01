//! Reading the archive.
//!
//! One call answers a query, and what it hides is the whole of the format: how the query
//! is read, the point each reading is answered from, which shards hold it, the range reads
//! that fetch them, the two transducers, the postings and the ranking.
//!
//! **Nothing here stays up.** The archive is immutable and read by offset, so the index is
//! a file on a disk or an object in a bucket and never a process -- which is what lets the
//! search side keep what the tile side gained: one deployment, one failure mode, and a
//! generation in the URL rather than a cache to purge.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use arpentry_io::AsyncReadAt;

use arpentry_index::Rect;

use crate::archive::{Directory, HEADER, Header, Shelves, Slot, TIER_COUNT};
use crate::entry::{Entry, Kind};
use crate::error::{Error, Result};
use crate::normalize::normalize;
use crate::query::{Answer, Query, Viewport};
use crate::rank::{self, Match, Near, Weights};
use crate::reading::{self, Reading};
use crate::shard::{self, Asked, Shard};

/// How many bytes of opened shards an index keeps, counted inflated, as they are held.
///
/// **A typeahead asks the same viewport on every keystroke**, so without this the same
/// shards are fetched and inflated from scratch for every letter typed, and the inflate is
/// the larger half of what a query costs. Keeping them opened is what turns the second
/// keystroke and every one after it into the transducer walk alone.
///
/// A query that names a place can hold twenty shards at once, and a cache smaller than what
/// one keystroke reads drops each shard just before the next keystroke wants it again. Four
/// at the reader; around each of the [`PLACES`], up to [`NEAR`] of the deepest tier and one
/// of each other, the widest of which the reader's already are; the places shard or two the
/// names fall in; and, when the whole name is short of answers, a words shard per word and
/// [`FAR`] more where the name is.
///
/// Counted in bytes rather than in shards, because shards are not one size. A shard of
/// entries inflates to about a megabyte, in Switzerland's archive and the planet's alike,
/// but the planet's shards of places, cut by name and each place carrying its names in
/// every language it has one in, inflate to 2.7 MB at the median and 12.7 MB at most
/// (measured on the archive of 16 November 2026). Twenty-four of those at the median are
/// half the hundred and twenty-eight megabytes a Worker isolate has, and a reader typing
/// names in Japanese, whose shards of places are among the largest, could fill it with
/// them. Thirty-two megabytes holds a
/// keystroke's twenty shards of entries, or the largest shard of places twice with a few
/// beside it, and is a quarter of the isolate -- the same trade, and the same order of
/// size, as the sixteen decoded source tiles the relief overzoom already keeps.
const KEPT: usize = 32 << 20;

/// How many places one query is answered around.
///
/// Each costs a read or two the first time it is named, and the readings of one query can
/// name several -- `rue de lausanne morges` names Morges and, read the other way, the
/// village of Rue. Two leaves room for the second-best reading of where the reader means
/// without reading around every town a query's words happen to spell.
const PLACES: usize = 2;

/// How many shards of one tier the surroundings of a place are read from.
///
/// A place's surroundings are a disc a tile wide, and the quadtree's leaves are rarely
/// that small, so the disc meets one or two of them: the one holding the place, and the one
/// across the edge the pizzeria in the next village is on. Four is every quarter of a
/// corner, and past it the leaves are small because the city is dense, where the nearest
/// four already hold more than a typeahead shows.
const NEAR: usize = 4;

/// How many shards beyond the reader's a name is looked for in, when the reader's cannot
/// fill the answer.
///
/// The nearest shard that holds the name and the next one: shards are squares and entries
/// are points, so the square whose edge is nearest need not hold the nearest entry, and the
/// second is where the nearest one is when the first is not. Past two, the answer is
/// already a town or two away, which is what a reader asking for a name that is nowhere
/// near them wants to be told.
const FAR: usize = 2;

/// How many complete words of a query are looked up in the words index, each of which may
/// be a read of a megabyte. More than all but the longest names have; a text pasted whole
/// should not cost a read per word.
///
/// A name of more is looked for by its longest, which are the rarest as a rule. So it is
/// missed where [`FAR`] shards nearer the reader hold all of those and not the name.
const LOOKED_UP: usize = 16;

/// How many shards a lookup of what is here reads at most.
///
/// Two per tier: the one under the click and the one across the nearest edge. Only a disc
/// wider than the shards it meets reads that many, which is a reader clicking a map zoomed
/// out to a country, where "the nearest" among eight shards is as near as anyone can tell.
const HERE: usize = 8;

/// How many shards a lookup of what is around a place reads at most.
///
/// Four tiers, and up to four shards of each where a disc meets the corner of a quadtree
/// node. A disc a reader asks about is a neighbourhood, a few hundred metres to a few
/// kilometres, which meets one or two shards of each tier; more than this is a disc the
/// size of a canton, whose nearest shards hold more than one answer can carry anyway.
const AROUND: usize = 16;

/// How many shards a lookup of what is in an area reads at most.
///
/// As many as around a point. An area a reader asks about is usually what their screen
/// shows, and at any zoom that is a few shards of each tier: the wide tiers are few shards
/// for the whole world, and the deep ones are read only when the wide ones did not fill the
/// answer, which is when the area is small.
const WITHIN: usize = 16;

/// A gazetteer, opened over anything that reads at an offset.
///
/// Opening it costs two reads -- the head, then the three directories -- and answering a
/// query costs one read per tier, four at most, one for the places shard its name falls
/// in, a few more around a place it names, and, when the shards at the reader cannot fill
/// the answer, a words shard per word and two shards where the name is; none at all
/// for a shard already opened. The directories are held, so finding a shard costs no read
/// either.
#[derive(Debug)]
pub struct Index<S> {
    source: S,
    directory: Directory,
    places: Shelves,
    words: Shelves,
    /// The format the archive was written in, which its shards are read as.
    version: u32,
    entries: u64,
    /// The shards opened most recently, freshest first. Behind a lock rather than a cell
    /// so that one index serves a server's threads as well as a Worker's single one; it is
    /// taken only to look up and to insert, never across a read.
    opened: Mutex<Vec<(u64, Arc<Shard>)>>,
}

impl<S: AsyncReadAt> Index<S> {
    /// Opens the gazetteer.
    pub async fn open(source: S) -> Result<Self> {
        let mut head = [0u8; HEADER];
        source.read_exact_at(&mut head, 0).await?;
        let header = Header::decode(&head)?;
        // The three directories lie end to end, so one read fetches them all.
        let whole = header.directory.start..header.words.end;
        // Asked before any memory is: the length is only what the head says.
        if whole.end > source.len().await? {
            return Err(Error::Malformed {
                detail: "directories past the archive's end".to_owned(),
            });
        }
        let length = usize::try_from(whole.end - whole.start).map_err(|_| Error::Malformed {
            detail: "directories larger than this machine can hold".to_owned(),
        })?;
        let mut bytes = vec![0u8; length];
        source.read_exact_at(&mut bytes, whole.start).await?;
        let section = |range: &Range<u64>| -> Result<&[u8]> {
            let at = |offset: u64| {
                let from = offset.checked_sub(whole.start)?;
                usize::try_from(from).ok()
            };
            at(range.start)
                .zip(at(range.end))
                .and_then(|(start, end)| bytes.get(start..end))
                .ok_or_else(|| Error::Malformed {
                    detail: "a directory that lies outside the directories".to_owned(),
                })
        };
        Ok(Self {
            directory: Directory::decode(section(&header.directory)?, whole.start)?,
            places: Shelves::decode(section(&header.places)?, whole.start)?,
            words: Shelves::decode(section(&header.words)?, whole.start)?,
            source,
            version: header.version,
            entries: header.entries,
            opened: Mutex::new(Vec::new()),
        })
    }

    /// The shard lying in `stored`, opened, from memory if it was opened recently.
    ///
    /// Two queries missing on the same shard at once both read it, and the second replaces
    /// the first in the cache. That is a little duplicated work and no wrong answer: the
    /// archive is immutable, so the two reads cannot disagree, and holding the lock across
    /// the read to avoid it would serialize every query behind whichever one is fetching.
    async fn shard(&self, stored: Range<u64>) -> Result<Arc<Shard>> {
        if let Some(shard) = self.kept(stored.start) {
            return Ok(shard);
        }
        let length = usize::try_from(stored.end - stored.start).map_err(|_| Error::Malformed {
            detail: "a shard larger than this machine can hold".to_owned(),
        })?;
        let mut bytes = vec![0u8; length];
        self.source.read_exact_at(&mut bytes, stored.start).await?;
        let shard = Arc::new(Shard::open(&bytes, self.version)?);
        self.keep(stored.start, &shard);
        Ok(shard)
    }

    /// A shard already opened, moved to the front for having been wanted again.
    fn kept(&self, offset: u64) -> Option<Arc<Shard>> {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        let at = opened.iter().position(|(key, _)| *key == offset)?;
        let entry = opened.remove(at);
        let shard = Arc::clone(&entry.1);
        opened.insert(0, entry);
        Some(shard)
    }

    /// Keeps a shard, dropping the ones wanted longest ago when there is no room.
    fn keep(&self, offset: u64, shard: &Arc<Shard>) {
        let mut opened = self.opened.lock().unwrap_or_else(PoisonError::into_inner);
        opened.retain(|(key, _)| *key != offset);
        opened.insert(0, (offset, Arc::clone(shard)));
        fit(&mut opened, KEPT);
    }

    /// The answers to a query, best first, at most `query.limit` of them.
    ///
    /// Every reading of the query is answered and the answers compete in one ranking: the
    /// whole of it as a name, near the reader and among the places anywhere, and each way
    /// of reading it as a name and a place, around the place. See `reading` for why they
    /// compete rather than one being chosen.
    ///
    /// A name nowhere near the reader is looked for where it is. The reader's shards are
    /// read first because they are the nearest there are; when they cannot fill the answer,
    /// the name is looked up in the words index and read from the nearest shards that hold
    /// it, however far away they are -- `dieci` typed in Zermatt finds the one in Sion
    /// rather than telling the reader that nothing is called that.
    ///
    /// A query that matches nothing is an empty answer, not a failure: the only things that
    /// can fail here are the reads and an archive that is not one.
    pub async fn search(&self, query: &Query) -> Result<Vec<Answer>> {
        let readings = reading::readings(&query.text);
        if readings.is_empty() {
            // Nothing a name could be keyed by -- punctuation, or an empty box.
            return Ok(Vec::new());
        }
        let (viewport, weights) = (&query.viewport, &query.weights);

        // Every tier, at the one point the query is answered from. The wide tiers hold a
        // handful of shards that every reader opens, so they are all but always kept; the
        // deep ones follow an anchor that hardly moves while a word is typed. So the four
        // reads are two cold ones on the first keystroke of a session, and none after it.
        // The reads are awaited one after another because there are few of them and no
        // runtime is assumed beyond the source itself.
        let anchor = viewport.anchor();
        let mut read = Vec::new();
        let mut local = Vec::new();
        for tier in 0..TIER_COUNT {
            // A tier may hold nothing where the reader is looking.
            if let Some(slot) = self.directory.find(tier, anchor) {
                local.push(self.shard(slot.stored()).await?);
                read.push(slot);
            }
        }

        let mut answers = Answers::default();
        let mut naming = Vec::new();
        for reading in &readings {
            let Some(place) = &reading.place else {
                // The whole of it as a name. The places shard is read too, so that a town
                // is found from across the country whichever tier-2 shard it was cut into,
                // and a landmark from anywhere.
                let called = self.called(&reading.what).await?;
                let before = answers.len();
                answers.find(&local, &reading.what, viewport, weights);
                for shard in &called {
                    for (entry, quality) in found(shard, &reading.what) {
                        if is_settled(&entry) || names_most_of(&reading.what, &entry) {
                            let score = rank::score(&entry, quality, viewport, weights);
                            answers.add(entry, score);
                        }
                    }
                }
                // Short of an answer, the nearest shards that hold the name, wherever they
                // are. Only then, so that a name found at the reader costs no more reads
                // than it did.
                if answers.len() - before < query.limit {
                    let far = self.elsewhere(&reading.what, anchor, &read).await?;
                    answers.find(&far, &reading.what, viewport, weights);
                }
                continue;
            };
            naming.push((reading, place));
        }

        // A name and a place: where the reader means first, then what they want there.
        for (reading, place) in self.resolve(&naming, &local, query).await? {
            let near = Near::new(&place);
            for shard in self.surroundings(&near.around).await? {
                for (entry, quality) in found(&shard, &reading.what) {
                    let score = rank::score_near(&entry, quality, &near, weights);
                    answers.add(entry, score);
                }
            }
        }

        Ok(answers.best(query.limit))
    }

    /// The places the readings name, best first, at most [`PLACES`] of them, each with the
    /// reading that named it.
    ///
    /// A place is looked for among the places by name, which finds a town wherever it is,
    /// and in the shards already open at the reader, which finds the hamlet down the road
    /// that the places index is too coarse to hold. Only a settlement or a boundary counts,
    /// and only by its whole name or the start of it: `lausanne` names Lausanne and not
    /// Romanel-sur-Lausanne, whose name merely contains it. The candidates are ranked as any
    /// answer is, from the reader, so `dieci buch` means the Buch the reader is nearest to
    /// among those that matter as much.
    async fn resolve<'q>(
        &self,
        naming: &[(&'q Reading, &Asked)],
        local: &[Arc<Shard>],
        query: &Query,
    ) -> Result<Vec<(&'q Reading, Entry)>> {
        let mut places: Vec<(f64, usize, &'q Reading, Entry)> = Vec::new();
        for (at, (reading, place)) in naming.iter().enumerate() {
            let called = self.called(place).await?;
            for shard in called.iter().chain(local) {
                for (entry, quality) in found(shard, place) {
                    if !is_settled(&entry) || quality == Match::Term {
                        continue;
                    }
                    let score = rank::score(&entry, quality, &query.viewport, &query.weights);
                    places.push((score, at, reading, entry));
                }
            }
        }
        places.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        // One place is read once per reading, however many shards it was found in.
        let mut chosen: Vec<(usize, &'q Reading, Entry)> = Vec::new();
        for (_, at, reading, entry) in places {
            let seen = chosen
                .iter()
                .any(|(was, _, place)| *was == at && place.identity() == entry.identity());
            if !seen {
                chosen.push((at, reading, entry));
            }
            if chosen.len() == PLACES {
                break;
            }
        }
        Ok(chosen
            .into_iter()
            .map(|(_, reading, entry)| (reading, entry))
            .collect())
    }

    /// The places shards a name, or a name beginning with it, falls in.
    async fn called(&self, asked: &Asked) -> Result<Vec<Arc<Shard>>> {
        let mut shards = Vec::new();
        for stored in self.places.covering(&asked.key) {
            shards.push(self.shard(stored).await?);
        }
        Ok(shards)
    }

    /// The shards nearest `point` that hold every word asked, besides those already
    /// `read`, at most [`FAR`] of them.
    ///
    /// Asked of the words index as a shard is asked of its terms -- every complete word
    /// exactly, the last as a prefix -- but each word in the shard of the index its key
    /// falls in, since the words were cut by key and a query's words are rarely neighbours.
    /// The words shard of a complete word is the one its prefix was looked up in while it
    /// was being typed, so it is already opened.
    ///
    /// A shard holding every word need not hold one name with all of them, so the answer is
    /// where a name *may* be; reading it says whether it is. That is also why some of the
    /// words will do, [`LOOKED_UP`] of them.
    async fn elsewhere(
        &self,
        asked: &Asked,
        point: [f64; 2],
        read: &[Slot],
    ) -> Result<Vec<Arc<Shard>>> {
        let mut required = Vec::new();
        for word in looked_up(&asked.complete) {
            let holding = match self.words.holding(word) {
                Some(stored) => self.shard(stored).await?.term(word),
                None => Vec::new(),
            };
            if holding.is_empty() {
                // A word that occurs nowhere: no shard holds the name.
                return Ok(Vec::new());
            }
            required.push(holding);
        }
        let mut lists = Vec::new();
        for stored in self.words.covering(&asked.last) {
            lists.push(self.shard(stored).await?.terms_from(&asked.last));
        }
        let holding = shard::intersect(&required, shard::union(lists));

        let mut shards = Vec::new();
        let unread = self.directory.nearest(&holding, point);
        for slot in unread
            .into_iter()
            .filter(|slot| !read.contains(slot))
            .take(FAR)
        {
            shards.push(self.shard(slot.stored()).await?);
        }
        Ok(shards)
    }

    /// The shards of every tier that hold anything in the surroundings a viewport spans.
    async fn surroundings(&self, viewport: &Viewport) -> Result<Vec<Arc<Shard>>> {
        let mut shards = Vec::new();
        for tier in 0..TIER_COUNT {
            let near = self
                .directory
                .near(tier, viewport.centre, viewport.across(), NEAR);
            for slot in near {
                shards.push(self.shard(slot.stored()).await?);
            }
        }
        Ok(shards)
    }

    /// The entry of `kind` nearest `point`, no further than `radius` Web Mercator metres
    /// from it: what is here, for a reader who clicked the map rather than typed a name.
    ///
    /// `None` when nothing of that kind is that close, which is an answer and not a
    /// failure: a click in a field has nothing to name. The radius is the caller's to
    /// choose, because it is a tolerance on the screen -- a few dozen pixels at the zoom
    /// clicked -- and the screen is Web Mercator, so these metres are its metres.
    ///
    /// The shards meeting the disc are read nearest first, whichever tier holds them, and
    /// the reading stops once the next one lies further than the nearest entry found, so
    /// the answer is exact and costs one read or two at the zooms a reader clicks things
    /// at. At the widest zooms, where the disc spans a country, at most [`HERE`] shards are
    /// read, and the answer is the nearest among them. The shards are the ones a search
    /// from the same place reads, and are kept with them.
    ///
    /// The answer is not ranked against anything, so its score is zero.
    pub async fn nearest(
        &self,
        point: [f64; 2],
        radius: f64,
        kind: Kind,
    ) -> Result<Option<Answer>> {
        self.closest(point, radius, |shard| shard.nearest(point, radius, kind))
            .await
    }

    /// The entry of the feature the map draws as `name` at `point`: what a reader clicked,
    /// when they clicked something the map draws.
    ///
    /// The tiles carry a feature's name and where it is drawn, and not its identifier,
    /// which would make every tile a fifth larger. A name is what the builder merged
    /// entries by, so the name and the point pick out the one entry: the nearest going by
    /// that name, among any of its names, no further than `radius`. That is how far an
    /// entry may lie from where its feature is drawn -- a label point computed apart from
    /// the tiles', or a shop mapped twice and merged into the other a few tens of metres
    /// away. The shards read are those around the point, as [`nearest`](Self::nearest)
    /// reads, so a click usually costs no read at all.
    ///
    /// `None` when nothing there goes by the name: a feature the gazetteer does not hold,
    /// which a caller answers from what the tile says of it. Its score is zero.
    pub async fn named(&self, name: &str, point: [f64; 2], radius: f64) -> Result<Option<Answer>> {
        let key = normalize(name);
        if key.is_empty() {
            return Ok(None);
        }
        self.closest(point, radius, |shard| shard.named(&key, point, radius))
            .await
    }

    /// Every entry of one of `kinds` within `radius` Web Mercator metres of `point`,
    /// nearest first, at most `limit` of them: what is around a place, for a reader who
    /// asks what is there rather than what one thing is called.
    ///
    /// The shards meeting the disc are read nearest first, whichever tier holds them, and
    /// the reading stops once `limit` entries are held and the next shard lies further than
    /// the furthest of them, so the answer is exact. A disc wider than [`AROUND`] shards
    /// is answered from the nearest of them, which is what is nearest the point and leaves
    /// out only what lies at the disc's edge. Only the entries kept are decoded: a shard is
    /// scanned by the points that lead its records.
    ///
    /// No kinds, a limit of zero or a disc holding nothing is an empty answer and not a
    /// failure. The answers are not ranked against anything, so their score is zero.
    pub async fn around(
        &self,
        point: [f64; 2],
        radius: f64,
        kinds: &[Kind],
        limit: usize,
    ) -> Result<Vec<Answer>> {
        let mut found: Vec<(f64, Entry)> = Vec::new();
        if kinds.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        for (bound, slot) in self
            .directory
            .within(point, radius)
            .into_iter()
            .take(AROUND)
        {
            let furthest = (found.len() >= limit).then(|| found[found.len() - 1].0);
            if furthest.is_some_and(|furthest| bound > furthest) {
                break;
            }
            let shard = self.shard(slot.stored()).await?;
            let mut near = shard.within(point, radius, kinds);
            near.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (distance, index) in near.into_iter().take(limit) {
                if furthest.is_some_and(|furthest| distance >= furthest) {
                    break;
                }
                if let Some(entry) = shard.entry(index) {
                    found.push((distance, entry));
                }
            }
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            found.truncate(limit);
        }
        Ok(found
            .into_iter()
            .map(|(_, entry)| Answer::new(entry, 0.0))
            .collect())
    }

    /// Every entry of one of `kinds` inside `area`, in Web Mercator metres, the most
    /// prominent first, at most `limit` of them: what is in an area, for a reader who asks
    /// what a view or a town holds rather than what is near one point.
    ///
    /// Most prominent first because an area has no point to be near: the order is the one
    /// the map labels in, the town before the museum before the bakery, and entries of one
    /// prominence run from the middle of the area outwards. That order is the archive's
    /// own -- every entry of a tier is more prominent than every entry of the next -- so
    /// the tiers are read in it and the reading stops after the first tier that fills the
    /// answer: an area the size of a country costs the few wide shards that hold its towns,
    /// not the thousands that hold its shops. Within a tier, every shard meeting the area
    /// is read, so the answer is exact; past [`WITHIN`] shards in all, the last tier read
    /// is read in those nearest the middle of the area.
    ///
    /// No kinds, a limit of zero or an area holding nothing is an empty answer and not a
    /// failure. The answers are not ranked against anything, so their score is zero.
    pub async fn within(&self, area: Rect, kinds: &[Kind], limit: usize) -> Result<Vec<Answer>> {
        let mut found: Vec<Answer> = Vec::new();
        if kinds.is_empty() || limit == 0 {
            return Ok(found);
        }
        let middle = area.centre();
        let mut slots = self
            .directory
            .meeting(area)
            .into_iter()
            .take(WITHIN)
            .peekable();
        for tier in 0..TIER_COUNT {
            if found.len() >= limit {
                break;
            }
            let mut inside: Vec<(u8, f64, Arc<Shard>, u32)> = Vec::new();
            while let Some((_, slot)) = slots.next_if(|(of, _)| *of == tier) {
                let shard = self.shard(slot.stored()).await?;
                for (prominence, point, index) in shard.inside(area, kinds) {
                    let from_middle = (point[0] - middle[0]).hypot(point[1] - middle[1]);
                    inside.push((prominence, from_middle, Arc::clone(&shard), index));
                }
            }
            inside.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            let room = limit - found.len();
            for (_, _, shard, index) in inside.into_iter().take(room) {
                if let Some(entry) = shard.entry(index) {
                    found.push(Answer::new(entry, 0.0));
                }
            }
        }
        Ok(found)
    }

    /// The nearest entry `find` picks out of the shards within `radius` of `point`, which
    /// are read nearest first until the next lies further than what has been found, and
    /// at most [`HERE`] of them.
    async fn closest(
        &self,
        point: [f64; 2],
        radius: f64,
        find: impl Fn(&Shard) -> Option<(f64, u32)>,
    ) -> Result<Option<Answer>> {
        let mut nearest: Option<(f64, Entry)> = None;
        for (bound, slot) in self.directory.within(point, radius).into_iter().take(HERE) {
            if nearest
                .as_ref()
                .is_some_and(|(distance, _)| bound > *distance)
            {
                break;
            }
            let shard = self.shard(slot.stored()).await?;
            let Some((distance, index)) = find(&shard) else {
                continue;
            };
            if nearest.as_ref().is_none_or(|(best, _)| distance < *best)
                && let Some(entry) = shard.entry(index)
            {
                nearest = Some((distance, entry));
            }
        }
        Ok(nearest.map(|(_, entry)| Answer::new(entry, 0.0)))
    }

    /// How many entries the archive holds.
    #[must_use]
    pub fn entries(&self) -> u64 {
        self.entries
    }

    /// What the archive is read through.
    ///
    /// For a caller that wants to know what its own source was asked -- how many ranged
    /// gets a query cost, say -- which is otherwise the index's business alone.
    #[must_use]
    pub fn source(&self) -> &S {
        &self.source
    }

    /// How many shards it is cut into: those cut in space, the places cut by name, and the
    /// words cut by key.
    #[must_use]
    pub fn shards(&self) -> usize {
        self.directory.len() + self.places.len() + self.words.len()
    }
}

/// The complete words of a query to look up: its [`LOOKED_UP`] longest, each once.
fn looked_up(complete: &[String]) -> Vec<&str> {
    let mut words: Vec<&str> = complete.iter().map(String::as_str).collect();
    words.sort_unstable_by_key(|word| (Reverse(word.chars().count()), *word));
    words.dedup();
    words.truncate(LOOKED_UP);
    words
}

/// What a shard holds that answers `asked`, and how well each matched.
fn found(shard: &Shard, asked: &Asked) -> Vec<(Entry, Match)> {
    shard
        .find(asked)
        .into_iter()
        .filter_map(|found| Some((shard.entry(found.index)?, found.quality)))
        .collect()
}

/// Whether an entry is somewhere a reader can mean by *near there*: a settlement or a
/// boundary.
fn is_settled(entry: &Entry) -> bool {
    matches!(entry.kind, Kind::Place | Kind::Administrative)
}

/// Whether what was asked is a name of the entry, or the first three quarters of one.
///
/// What a landmark has to be called to be meant. It goes by a name in every language, and
/// ranks with the cities: asked for by any word of any of them it would be the answer to
/// most of what is half typed or mistyped -- `post` the Universal Postal Union's -- and by
/// half a name, `stadion` was Geneva's to a reader in Bern.
fn names_most_of(asked: &Asked, entry: &Entry) -> bool {
    entry.names.iter().any(|name| {
        let key = normalize(name);
        key.starts_with(&asked.key) && asked.key.chars().count() * 4 >= key.chars().count() * 3
    })
}

/// Drops the opened shards wanted longest ago, from the back, until the rest hold at most
/// `budget` bytes.
///
/// The freshest stays whatever its size: a query is reading it, so dropping it would free
/// nothing, and the next keystroke would read and inflate it again.
fn fit(opened: &mut Vec<(u64, Arc<Shard>)>, budget: usize) {
    let mut held = 0;
    let over = opened.iter().position(|(_, shard)| {
        held += shard.size();
        held > budget
    });
    if let Some(at) = over {
        opened.truncate(at.max(1));
    }
}

/// The answers of every reading, each entry once, with the best score any reading gave it.
///
/// An entry is found more than once now: a town in the spatial shards and in the places
/// shards, a pizzeria by the reading that names it and by the one that does not.
#[derive(Debug, Default)]
struct Answers {
    best: HashMap<(u64, [u64; 2], String), Answer>,
}

impl Answers {
    /// What these shards hold that answers `asked`, each scored from the viewport.
    fn find<'s>(
        &mut self,
        shards: impl IntoIterator<Item = &'s Arc<Shard>>,
        asked: &Asked,
        viewport: &Viewport,
        weights: &Weights,
    ) {
        for shard in shards {
            for (entry, quality) in found(shard, asked) {
                let score = rank::score(&entry, quality, viewport, weights);
                self.add(entry, score);
            }
        }
    }

    /// How many distinct entries have been answered.
    fn len(&self) -> usize {
        self.best.len()
    }

    fn add(&mut self, entry: Entry, score: f64) {
        let (feature, point, name) = entry.identity();
        let key = (feature, point, name.to_owned());
        match self.best.get(&key) {
            Some(held) if held.score() >= score => {}
            _ => {
                self.best.insert(key, Answer::new(entry, score));
            }
        }
    }

    /// The best `limit` of them, in order: descending, and by name where two score the
    /// same, so the same query gives the same order twice.
    fn best(self, limit: usize) -> Vec<Answer> {
        let mut answers: Vec<Answer> = self.best.into_values().collect();
        answers.sort_by(|a, b| {
            b.score()
                .total_cmp(&a.score())
                .then_with(|| a.name().cmp(b.name()))
                .then_with(|| a.locality().cmp(&b.locality()))
                .then_with(|| a.feature().cmp(&b.feature()))
        });
        answers.truncate(limit);
        answers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::Details;

    /// A shard of `count` streets, opened and kept at `offset`: the more streets, the more
    /// bytes it holds, and two of one count hold the same.
    fn opened(offset: u64, count: u64) -> (u64, Arc<Shard>) {
        let entries: Vec<Entry> = (0..count)
            .map(|feature| Entry {
                names: vec![format!("Strasse {feature}")],
                point: [0.0, 0.0],
                kind: Kind::Street,
                prominence: 16,
                locality: None,
                feature,
                details: Details::default(),
            })
            .collect();
        let stored = shard::written(&entries);
        let shard = Shard::open(&stored, crate::archive::VERSION).expect("opened");
        (offset, Arc::new(shard))
    }

    #[test]
    fn a_pasted_text_is_looked_up_by_its_longest_words_each_once() {
        let words = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(looked_up(&words("rue de la rue")), ["rue", "de", "la"]);
        let mut text = vec!["de".to_owned(); 400];
        text.extend((0..400).map(|word| format!("mot{word}")));
        text.push("conservatoire".to_owned());
        let looked = looked_up(&text);
        assert_eq!(looked.len(), LOOKED_UP);
        assert_eq!(looked[0], "conservatoire");
        assert!(!looked.contains(&"de"));
    }

    fn offsets(opened: &[(u64, Arc<Shard>)]) -> Vec<u64> {
        opened.iter().map(|(offset, _)| *offset).collect()
    }

    #[test]
    fn the_shards_wanted_longest_ago_go_once_the_rest_fill_the_budget() {
        let mut kept = vec![opened(1, 100), opened(2, 100), opened(3, 100)];
        let one = kept[0].1.size();

        fit(&mut kept, 3 * one);
        assert_eq!(offsets(&kept), [1, 2, 3], "all three fit");

        // Room for two and a half: the third, at the back, was wanted longest ago.
        fit(&mut kept, 2 * one + one / 2);
        assert_eq!(offsets(&kept), [1, 2]);
    }

    #[test]
    fn a_large_shard_takes_the_room_of_several_small_ones() {
        let mut kept = vec![opened(1, 2_000), opened(2, 10), opened(3, 10)];
        let budget = kept[0].1.size() + kept[1].1.size();
        fit(&mut kept, budget);
        assert_eq!(offsets(&kept), [1, 2]);
    }

    #[test]
    fn the_shard_being_read_stays_however_large_it_is() {
        let mut kept = vec![opened(1, 2_000), opened(2, 10)];
        let small = kept[1].1.size();
        fit(&mut kept, small);
        assert_eq!(offsets(&kept), [1]);
    }
}
