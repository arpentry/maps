//! The bytes of the archive: the header, the directory, blocks and tiles, each encoded and
//! decoded here and nowhere else.

use std::io::{Read, Write};
use std::ops::Range;

use crate::point::Point;
use crate::profile::Class;
use crate::search::{Expansion, Record, Via};
use crate::{Error, Result};

pub(crate) const MAGIC: &[u8; 8] = b"ARPROUTE";
pub(crate) const VERSION: u32 = 7;
pub(crate) const HEADER: usize = 64;
/// How far past its border a snap tile holds edges, in metres: a point nearer than this to
/// an edge finds it in its own tile, whatever tile the edge lies in.
pub(crate) const SNAP_BUFFER: f64 = 100.0;

/// The fixed start of the file: enough to read the directory and the top in one more read.
///
/// The magic, the version and the profile are where every version has had them, so that a
/// tool can tell which archive a file is without reading it as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub profile: u32,
    pub vertices: u32,
    pub zoom: u32,
    pub directory: u64,
    pub top: u64,
}

impl Header {
    /// Where the blocks and tiles start: every offset in the directory counts from here.
    pub(crate) fn data(&self) -> u64 {
        HEADER as u64 + self.directory + self.top
    }

    pub(crate) fn encode(&self) -> [u8; HEADER] {
        let mut bytes = [0u8; HEADER];
        bytes[..8].copy_from_slice(MAGIC);
        bytes[8..12].copy_from_slice(&VERSION.to_le_bytes());
        bytes[12..16].copy_from_slice(&self.profile.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.vertices.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.zoom.to_le_bytes());
        bytes[24..32].copy_from_slice(&self.directory.to_le_bytes());
        bytes[32..40].copy_from_slice(&self.top.to_le_bytes());
        bytes
    }

    pub(crate) fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return Err(Error::Format("not a routing archive".into()));
        }
        let mut cursor = Cursor::new(&bytes[8..HEADER]);
        let version = cursor.u32()?;
        if version != VERSION {
            return Err(Error::Format(format!("version {version}, not {VERSION}")));
        }
        let header = Header {
            profile: cursor.u32()?,
            vertices: cursor.u32()?,
            zoom: cursor.u32()?,
            directory: cursor.u64()?,
            top: cursor.u64()?,
        };
        // A key's column and row are 32 bits, so a zoom is under 32; and the sections an
        // opened archive holds in memory are each less than 4 GiB, as a block is.
        if header.zoom >= u32::BITS || header.directory.max(header.top) > u64::from(u32::MAX) {
            return Err(Error::Format("a header out of bounds".into()));
        }
        Ok(header)
    }
}

/// What stands in the directory for no piece, no through block: nothing above, or nothing
/// to read.
pub(crate) const NONE: u32 = u32::MAX;

/// Past any byte of any archive. A span read off an archive ends before it, so that adding
/// to where a span ends -- where the data starts, the gap to the next -- never overflows.
const FARTHEST: u64 = 1 << 62;

/// Bytes of the archive past the header, directory and top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Span {
    pub offset: u64,
    pub length: u32,
}

/// How many zooms above the snap tiles a page of their directory is cut: a page names the
/// tiles of one tile that many zooms up, 4,096 at most.
///
/// At a snap zoom of 14 a page is a tile of zoom 8, some 100 km wide in Europe: the ends of
/// a route in one region share a page, and the whole Earth has 65,536, so the list of
/// pages an opened archive keeps is small wherever the roads are.
const PAGE_ZOOMS: u32 = 6;

/// A web-mercator tile at the archive's snap zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct TileKey {
    pub x: u32,
    pub y: u32,
}

impl TileKey {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the tiles of the zoom"
    )]
    pub(crate) fn containing(point: Point, zoom: u32) -> Self {
        let n = f64::from(1u32 << zoom);
        let x = (point.lon() + 180.0) / 360.0 * n;
        let lat = point.lat().to_radians();
        let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
        TileKey {
            x: x.clamp(0.0, n - 1.0) as u32,
            y: y.clamp(0.0, n - 1.0) as u32,
        }
    }

    /// West, south, east and north, in degrees.
    pub(crate) fn bounds(self, zoom: u32) -> [f64; 4] {
        let n = f64::from(1u32 << zoom);
        let lon = |x: f64| x / n * 360.0 - 180.0;
        let lat = |y: f64| {
            (std::f64::consts::PI * (1.0 - 2.0 * y / n))
                .sinh()
                .atan()
                .to_degrees()
        };
        let (x, y) = (f64::from(self.x), f64::from(self.y));
        [lon(x), lat(y + 1.0), lon(x + 1.0), lat(y)]
    }

    /// The page of the tile directory that names this tile: the key of the tile
    /// [`PAGE_ZOOMS`] zooms above that holds it.
    pub(crate) fn page(self) -> TileKey {
        TileKey {
            x: self.x >> PAGE_ZOOMS,
            y: self.y >> PAGE_ZOOMS,
        }
    }
}

/// A number for every rank, kept as the ranks where it changes.
///
/// The ranks of a cell are one range, and what the directory says of a rank it says of a
/// connected part of the separator tree at a time. So the runs are a few per piece or
/// through block, however many cells and vertices those hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Runs {
    /// Where each run starts, ascending from zero.
    starts: Vec<u32>,
    /// The number of each run's ranks, [`NONE`] for none.
    numbers: Vec<u32>,
}

impl Runs {
    /// The runs of ranges of ranks given by where each starts, ascending, and its number:
    /// a range runs to the start of the next, and neighbours with one number are one run.
    /// A range that starts where the next does holds no rank, and leaves no run.
    pub(crate) fn new(ranges: impl IntoIterator<Item = (u32, u32)>) -> Self {
        let mut runs = Runs::default();
        for (start, number) in ranges {
            if runs.starts.last() == Some(&start) {
                runs.starts.pop();
                runs.numbers.pop();
            }
            if runs.numbers.last() != Some(&number) {
                runs.starts.push(start);
                runs.numbers.push(number);
            }
        }
        runs
    }

    /// The number of a rank, `None` for [`NONE`] and for a rank before the first run.
    fn at(&self, rank: u32) -> Option<u32> {
        let index = self.starts.partition_point(|&start| start <= rank);
        let number = self.numbers[index.checked_sub(1)?];
        (number != NONE).then_some(number)
    }

    fn size(&self) -> usize {
        size_of_val(self.starts.as_slice()) + size_of_val(self.numbers.as_slice())
    }

    fn encode(&self, bytes: &mut Bytes) {
        bytes.u32(len(self.starts.len()));
        self.starts.iter().for_each(|&start| bytes.u32(start));
        self.numbers.iter().for_each(|&number| bytes.u32(number));
    }

    /// Runs whose numbers are all [`NONE`] or under `count`, so that a number read off
    /// them is an index.
    fn decode(cursor: &mut Cursor<'_>, count: usize) -> Result<Self> {
        let length = cursor.u32()? as usize;
        let starts = cursor.u32s(length)?;
        let numbers = cursor.u32s(length)?;
        let ordered = starts.first().is_none_or(|&first| first == 0)
            && starts.windows(2).all(|pair| pair[0] < pair[1]);
        let within = numbers
            .iter()
            .all(|&number| number == NONE || (number as usize) < count);
        if !ordered || !within {
            return Err(Error::Format("the directory's runs out of order".into()));
        }
        Ok(Runs { starts, numbers })
    }
}

/// What an opened archive keeps of where its blocks are: what a route asks that no block
/// or tile it has read answers.
///
/// Until version 7 the directory named every leaf and every snap tile, and was read whole:
/// for the planet, 84 to 103 MiB deflated and several times that in memory, where an
/// isolate has 128 MB (`docs/routing.md` §12). Now each fact is kept where a route comes
/// by it:
///
/// - the leaf an edge ends in is named by the snap tile that holds the edge
///   ([`Tile::leaf`]), which a route has read by the time it climbs;
/// - the pieces above a rank, and the through block a path through it unpacks into, are
///   kept here as [`Runs`]: a few numbers per piece and through block, not per cell;
/// - the tile of a snap area is named by a [`Page`], read the first time a route starts
///   or ends in its area, and the pages are listed here.
///
/// So what is kept grows with the pieces, the through blocks and the pages, which the
/// writer cuts by size, and not with the leaves or the tiles, which grow with the graph.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Directory {
    /// Where each piece is, and the number of the piece next above it, [`NONE`] under the
    /// top: a piece comes before the one above it.
    pub pieces: Vec<(Span, u32)>,
    /// For every rank, the piece that holds it, or the first above the leaf that does.
    pub piece_of: Runs,
    /// Where each through block is.
    pub through: Vec<Span>,
    /// For every rank, the through block that holds what a path through it unpacks into.
    pub through_of: Runs,
    /// Where each page of the tile directory is, ascending by [`TileKey::page`].
    pub pages: Vec<(TileKey, Span)>,
}

impl Directory {
    /// The pieces a search from `rank` climbs through, lowest first: the one that holds
    /// the rank, or the first above its leaf, then those above, up to the top. None for a
    /// rank of the top, or of a leaf right under it.
    ///
    /// Every ancestor of a vertex in the elimination tree lies in its own cell or in the
    /// separator of a cell above it. So these pieces, the leaf the vertex may lie in and
    /// the top hold everything the search visits, and they are known before it starts.
    pub(crate) fn above(&self, rank: u32) -> impl Iterator<Item = Span> + '_ {
        let mut next = self.piece_of.at(rank);
        // A piece is above those before it, so the walk ends.
        std::iter::from_fn(move || {
            let (span, above) = *self.pieces.get(next? as usize)?;
            next = (above != NONE).then_some(above);
            Some(span)
        })
    }

    /// The block that holds what a path through `rank` unpacks into, and no more of its
    /// record: `None` for a rank of the top, and for one no path passes.
    pub(crate) fn through(&self, rank: u32) -> Option<Span> {
        let number = self.through_of.at(rank)?;
        self.through.get(number as usize).copied()
    }

    /// The page that names the tile with this key, `None` where the archive has no tile
    /// anywhere near.
    pub(crate) fn page(&self, key: TileKey) -> Option<Span> {
        let page = key.page();
        let index = self
            .pages
            .binary_search_by_key(&page, |(key, _)| *key)
            .ok()?;
        Some(self.pages[index].1)
    }

    /// The pages that name the tiles of a rectangle, given the keys of its north-west and
    /// south-east corners.
    pub(crate) fn pages_within(&self, first: TileKey, last: TileKey) -> Vec<Span> {
        let (first, last) = (first.page(), last.page());
        let start = self.pages.partition_point(|(key, _)| key.x < first.x);
        self.pages[start..]
            .iter()
            .take_while(|(key, _)| key.x <= last.x)
            .filter(|(key, _)| (first.y..=last.y).contains(&key.y))
            .map(|&(_, span)| span)
            .collect()
    }

    /// Every page of the tile directory.
    pub(crate) fn every_page(&self) -> impl Iterator<Item = Span> + '_ {
        self.pages.iter().map(|&(_, span)| span)
    }

    /// About how many bytes of memory the directory holds.
    pub(crate) fn size(&self) -> usize {
        size_of_val(self.pieces.as_slice())
            + size_of_val(self.through.as_slice())
            + size_of_val(self.pages.as_slice())
            + self.piece_of.size()
            + self.through_of.size()
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut bytes = Bytes::default();
        bytes.u32(len(self.pieces.len()));
        for &(span, above) in &self.pieces {
            bytes.span(span);
            bytes.u32(above);
        }
        self.piece_of.encode(&mut bytes);
        bytes.u32(len(self.through.len()));
        self.through.iter().for_each(|&span| bytes.span(span));
        self.through_of.encode(&mut bytes);
        bytes.u32(len(self.pages.len()));
        for &(key, span) in &self.pages {
            bytes.u32(key.x);
            bytes.u32(key.y);
            bytes.span(span);
        }
        deflate(&bytes.0)
    }

    pub(crate) fn decode(compressed: &[u8]) -> Result<Self> {
        let raw = inflate(compressed)?;
        let mut cursor = Cursor::new(&raw);
        let count = cursor.u32()? as usize;
        let pieces = (0..count)
            .map(|_| Ok((cursor.span()?, cursor.u32()?)))
            .collect::<Result<Vec<(Span, u32)>>>()?;
        // What ends a climb, whatever the bytes say: a piece names only a later one.
        let climbs = pieces.iter().enumerate().all(|(index, &(_, above))| {
            above == NONE || (index < above as usize && (above as usize) < count)
        });
        if !climbs {
            return Err(Error::Format("the directory's pieces out of order".into()));
        }
        let piece_of = Runs::decode(&mut cursor, count)?;
        let count = cursor.u32()? as usize;
        let through = (0..count)
            .map(|_| cursor.span())
            .collect::<Result<Vec<Span>>>()?;
        let through_of = Runs::decode(&mut cursor, count)?;
        let count = cursor.u32()? as usize;
        let pages = (0..count)
            .map(|_| {
                let key = TileKey {
                    x: cursor.u32()?,
                    y: cursor.u32()?,
                };
                Ok((key, cursor.span()?))
            })
            .collect::<Result<Vec<(TileKey, Span)>>>()?;
        if pages.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(Error::Format("the directory's pages out of order".into()));
        }
        Ok(Directory {
            pieces,
            piece_of,
            through,
            through_of,
            pages,
        })
    }
}

/// A page of the tile directory: where the snap tiles of one area are, by key. The area
/// is the tile [`TileKey::page`] names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Page {
    /// Ascending by key.
    tiles: Vec<(TileKey, Span)>,
}

impl Page {
    /// The tile with this key, `None` where the archive has none.
    pub(crate) fn tile(&self, key: TileKey) -> Option<Span> {
        let index = self
            .tiles
            .binary_search_by_key(&key, |(key, _)| *key)
            .ok()?;
        Some(self.tiles[index].1)
    }

    /// Every tile of the page, ascending by key.
    pub(crate) fn tiles(&self) -> &[(TileKey, Span)] {
        &self.tiles
    }

    /// About how many bytes of memory the page holds.
    pub(crate) fn size(&self) -> usize {
        size_of_val(self.tiles.as_slice())
    }

    /// The page of these tiles, ascending by key and written one right after the other:
    /// where the first starts, then each one's key and length.
    ///
    /// # Panics
    ///
    /// If a tile does not start where the one before it ends.
    pub(crate) fn encode(tiles: &[(TileKey, Span)]) -> Vec<u8> {
        let mut bytes = Bytes::default();
        bytes.u32(len(tiles.len()));
        let mut offset = tiles.first().map_or(0, |(_, span)| span.offset);
        bytes.u64(offset);
        for (_, span) in tiles {
            assert_eq!(span.offset, offset, "a page's tiles are written together");
            offset += u64::from(span.length);
        }
        for (key, _) in tiles {
            bytes.u32(key.x);
        }
        for (key, _) in tiles {
            bytes.u32(key.y);
        }
        for (_, span) in tiles {
            bytes.u32(span.length);
        }
        deflate(&bytes.0)
    }

    pub(crate) fn decode(compressed: &[u8]) -> Result<Self> {
        let raw = inflate(compressed)?;
        let mut cursor = Cursor::new(&raw);
        let count = cursor.u32()? as usize;
        let mut offset = cursor.u64()?;
        let (xs, ys) = (cursor.u32s(count)?, cursor.u32s(count)?);
        let lengths = cursor.u32s(count)?;
        let tiles: Vec<(TileKey, Span)> = (0..count)
            .map(|i| {
                let span = Span {
                    offset,
                    length: lengths[i],
                };
                offset = offset.saturating_add(u64::from(lengths[i]));
                (TileKey { x: xs[i], y: ys[i] }, span)
            })
            .collect();
        if offset > FARTHEST || tiles.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(Error::Format("a page's tiles out of order".into()));
        }
        Ok(Page { tiles })
    }
}

/// The records of some ranges of ranks, and the edges their arcs stand for, as a writer
/// gathers them: a column per field, encoded into the bytes a [`Block`] is read from.
#[derive(Debug, Clone, Default)]
pub(crate) struct BlockBuilder {
    pub ranges: Vec<(u32, u32)>,
    pub parent: Vec<u32>,
    pub first: Vec<u32>,
    pub heads: Vec<u32>,
    pub up: Vec<u32>,
    pub down: Vec<u32>,
    pub via_up: Vec<Via>,
    pub via_down: Vec<Via>,
    pub lengths: Vec<f32>,
    pub shapes: Shapes,
}

impl BlockBuilder {
    /// The block as stored: the length of its words in bytes, then the words deflated.
    ///
    /// Every value is four bytes, little-endian, so that once inflated the words are the
    /// columns: the ranges, each with how many vertices the ranges before it hold, then per
    /// vertex its parent and where its arcs start, per arc its head, weights and what it
    /// stands for each way, then the edges' lengths and shapes.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut bytes = Bytes::default();
        bytes.u32(len(self.ranges.len()));
        let mut before = 0;
        for &(start, end) in &self.ranges {
            bytes.u32(start);
            bytes.u32(end);
            bytes.u32(before);
            before += end - start;
        }
        bytes.u32(len(self.parent.len()));
        bytes.u32(len(self.heads.len()));
        let columns = [&self.parent, &self.first, &self.heads, &self.up, &self.down];
        for &value in columns.into_iter().flatten() {
            bytes.u32(value);
        }
        for &via in self.via_up.iter().chain(&self.via_down) {
            bytes.u32(via.to_bits());
        }
        bytes.u32(len(self.lengths.len()));
        self.lengths.iter().for_each(|&length| bytes.f32(length));
        self.shapes.encode(&mut bytes);
        let mut stored = len(bytes.0.len()).to_le_bytes().to_vec();
        stored.extend(deflate(&bytes.0));
        stored
    }
}

/// A block as read: its words, inflated, and where each column lies in them.
///
/// Nothing is copied out of the words. A record is a view of its columns where they lie,
/// and an edge's line, stored as the difference from one point to the next, is decoded
/// only when it is drawn. So a block in memory takes the size of its words and no more,
/// and decoding one is inflating it and checking that its columns fit.
#[derive(Debug)]
pub(crate) struct Block {
    words: Vec<u32>,
    ranges: Range<usize>,
    parent: Range<usize>,
    first: Range<usize>,
    heads: Range<usize>,
    up: Range<usize>,
    down: Range<usize>,
    via_up: Range<usize>,
    via_down: Range<usize>,
    lengths: Range<usize>,
    /// Where each edge's points start, as a count of points.
    lines: Range<usize>,
    /// Two words a point: the difference in longitude and latitude from the one before.
    points: Range<usize>,
    /// A word a point: its elevation in decimetres, or [`NO_HEIGHT`].
    heights: Range<usize>,
}

impl Block {
    fn column(&self, range: &Range<usize>) -> &[u32] {
        &self.words[range.clone()]
    }

    /// A column of what arcs stand for.
    fn vias(&self, range: &Range<usize>) -> &[Via] {
        bytemuck::cast_slice(self.column(range))
    }

    /// The ranges of ranks the block holds, ascending, each as its start, its end, and how
    /// many vertices the ranges before it hold.
    fn ranges(&self) -> &[[u32; 3]] {
        self.column(&self.ranges).as_chunks::<3>().0
    }

    /// The position of a rank among the block's vertices. A block of separators holds one
    /// range per cell, hundreds of them, so the range is searched for, not walked to.
    fn local(&self, rank: u32) -> Option<usize> {
        let ranges = self.ranges();
        let index = ranges
            .partition_point(|range| range[0] <= rank)
            .checked_sub(1)?;
        let [start, end, before] = ranges[index];
        (rank < end).then(|| (before + (rank - start)) as usize)
    }

    /// About how many bytes of memory the block holds.
    pub(crate) fn size(&self) -> usize {
        size_of_val(self.words.as_slice())
    }

    /// The record of a rank, if the block holds it, tagged with where it lives.
    pub(crate) fn record(&self, rank: u32, source: u32) -> Option<Record<'_>> {
        let local = self.local(rank)?;
        let first = self.column(&self.first);
        let arcs = first[local] as usize..first[local + 1] as usize;
        Some(Record {
            parent: self.column(&self.parent)[local],
            heads: &self.column(&self.heads)[arcs.clone()],
            up: &self.column(&self.up)[arcs.clone()],
            down: &self.column(&self.down)[arcs.clone()],
            via_up: &self.vias(&self.via_up)[arcs.clone()],
            via_down: &self.vias(&self.via_down)[arcs],
            source,
        })
    }

    /// The length of an edge, in metres.
    pub(crate) fn length(&self, edge: usize) -> f32 {
        f32::from_bits(self.column(&self.lengths)[edge])
    }

    /// The points of an edge's line, from its lower end to its higher, each with its
    /// elevation: not a number where the ground is not known.
    pub(crate) fn line(&self, edge: usize) -> impl Iterator<Item = (Point, f32)> + '_ {
        let lines = self.column(&self.lines);
        let points = lines[edge] as usize..lines[edge + 1] as usize;
        let (deltas, _) =
            self.column(&self.points)[2 * points.start..2 * points.end].as_chunks::<2>();
        let heights = self.column(&self.heights)[points].iter();
        let mut previous = Point::default();
        deltas.iter().zip(heights).map(move |(delta, &height)| {
            #[expect(clippy::cast_possible_wrap, reason = "stored as the bits of an i32")]
            let (lon, lat) = (delta[0] as i32, delta[1] as i32);
            previous = Point {
                lon: previous.lon.wrapping_add(lon),
                lat: previous.lat.wrapping_add(lat),
            };
            #[expect(clippy::cast_possible_wrap, reason = "stored as the bits of an i32")]
            (previous, height_of(height as i32))
        })
    }

    /// How many bytes of memory a stored block takes once read: the length it starts with.
    ///
    /// # Panics
    ///
    /// If `stored` is not a block as [`BlockBuilder::encode`] writes one.
    #[cfg(feature = "build")]
    pub(crate) fn memory(stored: &[u8]) -> u64 {
        let length = stored
            .first_chunk::<4>()
            .expect("a block starts with its length");
        u64::from(u32::from_le_bytes(*length))
    }

    pub(crate) fn decode(stored: &[u8]) -> Result<Self> {
        let words = inflate_words(stored)?;
        let mut columns = Columns::new(&words);
        let count = columns.word()?;
        let ranges = columns.take(3 * count)?;
        let (vertices, arcs) = (columns.word()?, columns.word()?);
        let parent = columns.take(vertices)?;
        let first = columns.take(vertices + 1)?;
        let [heads, up, down, via_up, via_down] = [(); 5].map(|()| columns.take(arcs));
        let edges = columns.word()?;
        let lengths = columns.take(edges)?;
        if columns.word()? != edges {
            return Err(Error::Format("a block's edges and shapes disagree".into()));
        }
        let lines = columns.take(edges + 1)?;
        let count = ascending(&words[lines.clone()], "a block's lines")?;
        let points = columns.take(2 * count)?;
        let heights = columns.take(count)?;
        columns.end()?;
        if ascending(&words[first.clone()], "a block's arcs")? != arcs {
            return Err(Error::Format("a block's arcs and records disagree".into()));
        }
        let block = Block {
            words: Vec::new(),
            ranges,
            parent,
            first,
            heads: heads?,
            up: up?,
            down: down?,
            via_up: via_up?,
            via_down: via_down?,
            lengths,
            lines,
            points,
            heights,
        };
        let block = Block { words, ..block };
        // An edge an arc stands for is one of the block's: what `line` and `length` rely on.
        // Every arc is looked at, with no early way out, which lets the compiler take many
        // at a time: a block has tens of thousands.
        let vias = [&block.via_up, &block.via_down].map(|column| block.vias(column));
        let past = vias.into_iter().flatten().fold(false, |past, via| {
            past | matches!(via.expansion(), Some(Expansion::Edge(edge)) if edge as usize >= edges)
        });
        if past {
            return Err(Error::Format("a block's arc is an edge it has not".into()));
        }
        // Ascending and apart, each counting the vertices before it: what `local` relies on.
        let (mut held, mut reached) = (0u64, 0u32);
        for &[start, end, before] in block.ranges() {
            if start < reached || end < start || u64::from(before) != held {
                return Err(Error::Format("a block's ranges out of order".into()));
            }
            held += u64::from(end - start);
            reached = end;
        }
        if held != vertices as u64 {
            return Err(Error::Format(
                "a block's ranges and records disagree".into(),
            ));
        }
        Ok(block)
    }
}

/// Where the columns of a block lie in its words, read off one after another, each checked
/// to fit.
struct Columns<'a> {
    words: &'a [u32],
    at: usize,
}

impl<'a> Columns<'a> {
    fn new(words: &'a [u32]) -> Self {
        Columns { words, at: 0 }
    }

    /// The next `count` words.
    fn take(&mut self, count: usize) -> Result<Range<usize>> {
        let end = self
            .at
            .checked_add(count)
            .filter(|&end| end <= self.words.len())
            .ok_or_else(|| Error::Format("a block shorter than its columns".into()))?;
        let range = self.at..end;
        self.at = end;
        Ok(range)
    }

    /// The next word, as a count.
    fn word(&mut self) -> Result<usize> {
        let range = self.take(1)?;
        Ok(self.words[range.start] as usize)
    }

    fn end(&self) -> Result<()> {
        if self.at == self.words.len() {
            Ok(())
        } else {
            Err(Error::Format("a block longer than its columns".into()))
        }
    }
}

/// The last of offsets that start at zero and never decrease: how many items they index.
fn ascending(offsets: &[u32], what: &str) -> Result<usize> {
    let starts = offsets.first() == Some(&0);
    if !starts || offsets.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(Error::Format(format!("{what} out of order")));
    }
    Ok(offsets.last().copied().unwrap_or(0) as usize)
}

/// A stored block's words: its length in bytes, then the words deflated, inflated where
/// they will be read.
fn inflate_words(stored: &[u8]) -> Result<Vec<u32>> {
    let Some((length, compressed)) = stored.split_first_chunk::<4>() else {
        return Err(Error::Format("truncated".into()));
    };
    let length = u32::from_le_bytes(*length) as usize;
    // Deflate shrinks nothing by more than about a thousandfold, which bounds what a
    // corrupt length could make the reader allocate.
    if !length.is_multiple_of(4) || length > compressed.len().saturating_mul(1032) + 64 {
        return Err(Error::Format(format!("a block of {length} bytes")));
    }
    let mut words = vec![0u32; length / 4];
    let mut decoder = flate2::read::DeflateDecoder::new(compressed);
    decoder
        .read_exact(bytemuck::cast_slice_mut(&mut words))
        .map_err(|error| Error::Format(format!("cannot inflate: {error}")))?;
    if decoder.read(&mut [0])? != 0 {
        return Err(Error::Format("a block longer than its length".into()));
    }
    // The words are stored little-endian; on such a machine this is nothing.
    for word in &mut words {
        *word = u32::from_le(*word);
    }
    Ok(words)
}

/// An edge a route may start or end on: its ends' ranks, as drawn, its weights, and what
/// kind of road it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TileEdge {
    /// The edge's number in the graph the archive was built from: the same edge in two
    /// tiles has the same number.
    pub edge: u32,
    pub tail: u32,
    pub head: u32,
    pub forward: u32,
    pub backward: u32,
    pub length: f32,
    pub class: Class,
}

/// A leaf cell: the ranks it holds, and where its block is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Leaf {
    pub start: u32,
    pub end: u32,
    pub block: Span,
}

/// The edges of one snap tile, and the leaf cells they end in.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tile {
    pub edges: Vec<TileEdge>,
    pub shapes: Shapes,
    /// The leaf cells that hold an end of an edge of the tile, ascending and apart. A
    /// route reads the tile to find where it starts, so the tile is where it learns which
    /// block its search starts in: no directory names the leaves, which are as many as
    /// the graph is large.
    pub leaves: Vec<Leaf>,
}

impl Tile {
    /// About how many bytes of memory the tile holds.
    pub(crate) fn size(&self) -> usize {
        size_of_val(self.edges.as_slice())
            + size_of_val(self.leaves.as_slice())
            + self.shapes.size()
    }

    /// The block of the leaf cell that holds `rank`, the end of an edge of the tile:
    /// `None` where it lies in a separator above the leaves, which
    /// [`Directory::above`] finds.
    pub(crate) fn leaf(&self, rank: u32) -> Option<Span> {
        let index = self.leaves.partition_point(|leaf| leaf.start <= rank);
        let leaf = self.leaves.get(index.checked_sub(1)?)?;
        (rank < leaf.end).then_some(leaf.block)
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut bytes = Bytes::default();
        bytes.u32(len(self.edges.len()));
        self.edges.iter().for_each(|edge| bytes.u32(edge.edge));
        self.edges.iter().for_each(|edge| bytes.u32(edge.tail));
        self.edges.iter().for_each(|edge| bytes.u32(edge.head));
        self.edges.iter().for_each(|edge| bytes.u32(edge.forward));
        self.edges.iter().for_each(|edge| bytes.u32(edge.backward));
        self.edges.iter().for_each(|edge| bytes.f32(edge.length));
        self.edges
            .iter()
            .for_each(|edge| bytes.u8(edge.class.code()));
        self.shapes.encode(&mut bytes);
        bytes.u32(len(self.leaves.len()));
        self.leaves.iter().for_each(|leaf| bytes.u32(leaf.start));
        self.leaves.iter().for_each(|leaf| bytes.u32(leaf.end));
        self.leaves.iter().for_each(|leaf| bytes.span(leaf.block));
        deflate(&bytes.0)
    }

    pub(crate) fn decode(compressed: &[u8]) -> Result<Self> {
        let raw = inflate(compressed)?;
        let mut cursor = Cursor::new(&raw);
        let count = cursor.u32()? as usize;
        let numbers = cursor.u32s(count)?;
        let (tails, heads) = (cursor.u32s(count)?, cursor.u32s(count)?);
        let (forward, backward) = (cursor.u32s(count)?, cursor.u32s(count)?);
        let lengths = cursor.f32s(count)?;
        let classes = (0..count)
            .map(|_| {
                let [code] = cursor.take()?;
                Class::from_code(code)
                    .ok_or_else(|| Error::Format(format!("no road class has code {code}")))
            })
            .collect::<Result<Vec<Class>>>()?;
        let shapes = Shapes::decode(&mut cursor)?;
        if shapes.len() != count {
            return Err(Error::Format("a tile's edges and shapes disagree".into()));
        }
        let held = cursor.u32()? as usize;
        let (starts, ends) = (cursor.u32s(held)?, cursor.u32s(held)?);
        let leaves = (0..held)
            .map(|i| {
                Ok(Leaf {
                    start: starts[i],
                    end: ends[i],
                    block: cursor.span()?,
                })
            })
            .collect::<Result<Vec<Leaf>>>()?;
        // Ascending and apart: what `leaf` relies on.
        let apart = leaves.iter().all(|leaf| leaf.start < leaf.end)
            && leaves.windows(2).all(|pair| pair[0].end <= pair[1].start);
        if !apart {
            return Err(Error::Format("a tile's leaves out of order".into()));
        }
        Ok(Tile {
            edges: (0..count)
                .map(|i| TileEdge {
                    edge: numbers[i],
                    tail: tails[i],
                    head: heads[i],
                    forward: forward[i],
                    backward: backward[i],
                    length: lengths[i],
                    class: classes[i],
                })
                .collect(),
            shapes,
            leaves,
        })
    }
}

/// A list of lines, stored as one run of points and where each line starts, with the
/// elevation of each point. Points are encoded as the difference from the previous point of
/// the same line, which deflate packs well; elevations as decimetres, with a value of their
/// own for a point whose ground is not known.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shapes {
    first: Vec<u32>,
    points: Vec<Point>,
    heights: Vec<f32>,
}

/// The decimetres of a point whose ground is not known.
const NO_HEIGHT: i32 = i32::MIN;

/// An elevation as stored, in metres: not a number where the ground is not known.
fn height_of(decimetres: i32) -> f32 {
    #[expect(clippy::cast_precision_loss, reason = "decimetres of an elevation")]
    if decimetres == NO_HEIGHT {
        f32::NAN
    } else {
        decimetres as f32 / 10.0
    }
}

impl Default for Shapes {
    fn default() -> Self {
        Shapes {
            first: vec![0],
            points: Vec::new(),
            heights: Vec::new(),
        }
    }
}

impl Shapes {
    /// Appends a line, with the elevation of each of its points: not a number where the
    /// ground is not known.
    pub(crate) fn push(
        &mut self,
        shape: impl IntoIterator<Item = Point>,
        heights: impl IntoIterator<Item = f32>,
    ) {
        self.points.extend(shape);
        self.heights.extend(heights);
        self.heights.resize(self.points.len(), f32::NAN);
        self.first.push(len(self.points.len()));
    }

    pub(crate) fn len(&self) -> usize {
        self.first.len() - 1
    }

    fn size(&self) -> usize {
        size_of_val(self.first.as_slice())
            + size_of_val(self.points.as_slice())
            + size_of_val(self.heights.as_slice())
    }

    pub(crate) fn get(&self, index: usize) -> &[Point] {
        &self.points[self.first[index] as usize..self.first[index + 1] as usize]
    }

    pub(crate) fn heights(&self, index: usize) -> &[f32] {
        &self.heights[self.first[index] as usize..self.first[index + 1] as usize]
    }

    fn encode(&self, bytes: &mut Bytes) {
        bytes.u32(len(self.len()));
        for &first in &self.first {
            bytes.u32(first);
        }
        for index in 0..self.len() {
            let mut previous = Point::default();
            for &point in self.get(index) {
                bytes.i32(point.lon.wrapping_sub(previous.lon));
                bytes.i32(point.lat.wrapping_sub(previous.lat));
                previous = point;
            }
        }
        for &height in &self.heights {
            #[expect(clippy::cast_possible_truncation, reason = "an elevation on Earth")]
            let decimetres = if height.is_nan() {
                NO_HEIGHT
            } else {
                (height * 10.0).round() as i32
            };
            bytes.i32(decimetres);
        }
    }

    fn decode(cursor: &mut Cursor<'_>) -> Result<Self> {
        let count = cursor.u32()? as usize;
        let mut first = vec![cursor.u32()?];
        first.extend(cursor.u32s(count)?);
        let total = ascending(&first, "a tile's shapes")?;
        // Twelve bytes a point, which bounds what a corrupt count could make the reader
        // allocate.
        if total > cursor.bytes.len() / 12 {
            return Err(Error::Format("truncated".into()));
        }
        let mut points = Vec::with_capacity(total);
        for pair in first.windows(2) {
            let mut previous = Point::default();
            for _ in pair[0]..pair[1] {
                previous = Point {
                    lon: previous.lon.wrapping_add(cursor.i32()?),
                    lat: previous.lat.wrapping_add(cursor.i32()?),
                };
                points.push(previous);
            }
        }
        let heights = (0..points.len())
            .map(|_| cursor.i32().map(height_of))
            .collect::<Result<_>>()?;
        Ok(Shapes {
            first,
            points,
            heights,
        })
    }
}

fn len(count: usize) -> u32 {
    u32::try_from(count).expect("fewer than 2^32 items in a block")
}

#[derive(Debug, Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn u8(&mut self, value: u8) {
        self.0.push(value);
    }

    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn span(&mut self, span: Span) {
        self.u64(span.offset);
        self.u32(span.length);
    }

    fn i32(&mut self, value: i32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn f32(&mut self, value: f32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
}

/// Reads little-endian values off a byte slice, failing rather than panicking past its end.
#[derive(Debug)]
struct Cursor<'a> {
    bytes: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Cursor { bytes }
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let Some((head, rest)) = self.bytes.split_first_chunk::<N>() else {
            return Err(Error::Format("truncated".into()));
        };
        self.bytes = rest;
        Ok(*head)
    }

    fn u32(&mut self) -> Result<u32> {
        self.take().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64> {
        self.take().map(u64::from_le_bytes)
    }

    fn span(&mut self) -> Result<Span> {
        let span = Span {
            offset: self.u64()?,
            length: self.u32()?,
        };
        if span.offset > FARTHEST {
            return Err(Error::Format("a span past any archive".into()));
        }
        Ok(span)
    }

    fn i32(&mut self) -> Result<i32> {
        self.take().map(i32::from_le_bytes)
    }

    fn u32s(&mut self, count: usize) -> Result<Vec<u32>> {
        (0..count).map(|_| self.u32()).collect()
    }

    fn f32s(&mut self, count: usize) -> Result<Vec<f32>> {
        (0..count)
            .map(|_| self.take().map(f32::from_le_bytes))
            .collect()
    }
}

fn deflate(raw: &[u8]) -> Vec<u8> {
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(raw).expect("writing to memory");
    encoder.finish().expect("writing to memory")
}

fn inflate(compressed: &[u8]) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(compressed)
        .read_to_end(&mut raw)
        .map_err(|error| Error::Format(format!("cannot inflate: {error}")))?;
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built() -> BlockBuilder {
        let mut shapes = Shapes::default();
        shapes.push(
            [
                Point::from_degrees(7.0, 46.0),
                Point::from_degrees(7.1, 46.1),
            ],
            [372.5, f32::NAN],
        );
        BlockBuilder {
            ranges: vec![(10, 12), (40, 41)],
            parent: vec![11, 40, u32::MAX],
            first: vec![0, 1, 2, 2],
            heads: vec![11, 40],
            up: vec![5, 6],
            down: vec![7, 8],
            via_up: vec![Via::edge(0), Via::through(3)],
            via_down: vec![Via::NONE, Via::through(3)],
            lengths: vec![12.5],
            shapes,
        }
    }

    #[test]
    fn a_block_reads_back_as_written() {
        let block = built();
        let read = Block::decode(&block.encode()).unwrap();
        let line: Vec<(Point, f32)> = read.line(0).collect();
        assert_eq!(
            line.iter().map(|&(point, _)| point).collect::<Vec<_>>(),
            block.shapes.get(0)
        );
        assert!((line[0].1 - 372.5).abs() < 1e-6);
        assert!(line[1].1.is_nan());
        assert!((read.length(0) - 12.5).abs() < 1e-6);
        assert_eq!(read.record(40, 0).unwrap().parent, u32::MAX);
        let record = read.record(10, 0).unwrap();
        assert_eq!(
            (record.heads, record.up, record.down),
            (&[11][..], &[5][..], &[7][..])
        );
        assert_eq!(record.via_up, &[Via::edge(0)]);
        assert_eq!(record.via_down, &[Via::NONE]);
        assert_eq!(read.record(11, 0).unwrap().via_up, &[Via::through(3)]);
        assert!(read.record(12, 0).is_none());
        let stored = block.encode();
        let words = u32::from_le_bytes(stored[..4].try_into().unwrap()) as usize;
        assert_eq!(
            read.size(),
            words,
            "a block takes its words in memory, and no more"
        );
    }

    #[test]
    fn a_corrupt_block_is_refused_rather_than_read() {
        let stored = built().encode();
        // Cut short, or claiming more words than it holds.
        assert!(Block::decode(&stored[..stored.len() - 3]).is_err());
        let mut longer = stored.clone();
        longer[..4].copy_from_slice(
            &(u32::from_le_bytes(stored[..4].try_into().unwrap()) + 4).to_le_bytes(),
        );
        assert!(Block::decode(&longer).is_err());
        // Arcs whose starts go backwards.
        let mut block = built();
        block.first = vec![0, 2, 1, 2];
        assert!(Block::decode(&block.encode()).is_err());
        // Ranges that hold more vertices than there are records.
        let mut block = built();
        block.ranges = vec![(10, 13), (40, 41)];
        assert!(Block::decode(&block.encode()).is_err());
        // An arc that is an edge past the block's.
        let mut block = built();
        block.via_down[0] = Via::edge(1);
        assert!(Block::decode(&block.encode()).is_err());
    }

    #[test]
    fn a_header_no_archive_has_is_refused() {
        let header = Header {
            profile: 0,
            vertices: 9,
            zoom: 14,
            directory: 100,
            top: 200,
        };
        assert_eq!(Header::decode(&header.encode()).unwrap(), header);
        let zoom = Header { zoom: 32, ..header };
        let top = Header {
            top: u64::MAX,
            ..header
        };
        assert!(Header::decode(&zoom.encode()).is_err());
        assert!(Header::decode(&top.encode()).is_err());
    }

    #[test]
    fn a_tile_whose_lines_do_not_fit_its_points_is_refused() {
        let tile = |first: Vec<u32>| Tile {
            edges: vec![
                TileEdge {
                    edge: 0,
                    tail: 0,
                    head: 1,
                    forward: 1,
                    backward: 1,
                    length: 1.0,
                    class: Class::Local,
                };
                first.len() - 1
            ],
            shapes: Shapes {
                first,
                points: vec![Point::default(); 2],
                heights: vec![0.0; 2],
            },
            leaves: Vec::new(),
        };
        assert!(Tile::decode(&tile(vec![0, 2]).encode()).is_ok());
        // A line that starts past the first point leaves the last past the end.
        assert!(Tile::decode(&tile(vec![1, 2]).encode()).is_err());
        // More points than the tile holds bytes for.
        let mut bytes = Bytes::default();
        bytes.u32(0);
        bytes.u32(0);
        bytes.u32(u32::MAX);
        assert!(Tile::decode(&deflate(&bytes.0)).is_err());
    }

    fn span(offset: u64) -> Span {
        Span { offset, length: 10 }
    }

    /// Two pieces under a third, and a leaf right under the top between them: ranks 0 to
    /// 9 are a leaf under the first piece, 10 to 19 the first piece's, 20 to 29 a leaf
    /// under the top, 30 to 39 the second piece's, 40 to 49 the third's, and the top's
    /// from 50.
    fn directory() -> Directory {
        Directory {
            pieces: vec![(span(100), 2), (span(200), 2), (span(300), NONE)],
            piece_of: Runs::new([(0, 0), (10, 0), (20, NONE), (30, 1), (40, 2), (50, NONE)]),
            through: vec![span(400), span(500)],
            through_of: Runs::new([(0, 0), (20, NONE), (30, 1), (50, NONE)]),
            pages: vec![
                (TileKey { x: 2, y: 5 }, span(600)),
                (TileKey { x: 2, y: 6 }, span(700)),
                (TileKey { x: 3, y: 5 }, span(800)),
            ],
        }
    }

    #[test]
    fn a_climb_is_the_pieces_above_a_rank_up_to_the_top() {
        let directory = directory();
        let above = |rank: u32| directory.above(rank).collect::<Vec<Span>>();
        // A leaf's rank and its separator's climb alike: the leaf's own block is the tile's
        // to name.
        assert_eq!(above(3), [span(100), span(300)]);
        assert_eq!(above(19), [span(100), span(300)]);
        assert_eq!(above(35), [span(200), span(300)]);
        assert_eq!(above(40), [span(300)]);
        // Under the top, and in it, there is nothing to climb through but the top.
        assert!(above(25).is_empty() && above(50).is_empty() && above(u32::MAX).is_empty());
        assert_eq!(directory.through(15), Some(span(400)));
        assert_eq!(directory.through(49), Some(span(500)));
        assert_eq!(directory.through(20), None);
        assert_eq!(directory.through(60), None);
    }

    #[test]
    fn neighbours_with_one_number_are_one_run() {
        let directory = directory();
        assert_eq!(directory.piece_of.starts, [0, 20, 30, 40, 50]);
        // A range that holds no rank leaves no run, between two of one number or not.
        let runs = Runs::new([(0, 1), (5, 2), (5, 1), (9, 3), (9, 4)]);
        assert_eq!((runs.starts, runs.numbers), (vec![0, 9], vec![1, 4]));
        assert_eq!(
            directory.size(),
            3 * size_of::<(Span, u32)>()
                + 2 * size_of::<Span>()
                + 3 * size_of::<(TileKey, Span)>()
                + (5 + 4) * 8
        );
    }

    #[test]
    fn a_directory_reads_back_as_written() {
        let directory = directory();
        assert_eq!(Directory::decode(&directory.encode()).unwrap(), directory);
        let empty = Directory::default();
        assert_eq!(Directory::decode(&empty.encode()).unwrap(), empty);
        assert!(empty.above(0).next().is_none() && empty.through(0).is_none());
    }

    #[test]
    fn a_corrupt_directory_is_refused_rather_than_read() {
        let stored = directory().encode();
        assert!(Directory::decode(&stored[..stored.len() - 3]).is_err());
        // A piece under itself, or under one that is not there: a climb that would not end.
        for above in [0, 3] {
            let mut directory = directory();
            directory.pieces[0].1 = above;
            assert!(Directory::decode(&directory.encode()).is_err(), "{above}");
        }
        // A rank of a piece or a through block that is not there.
        let mut directory = self::directory();
        directory.piece_of = Runs::new([(0, 3)]);
        assert!(Directory::decode(&directory.encode()).is_err());
        let mut directory = self::directory();
        directory.through_of = Runs::new([(0, 2)]);
        assert!(Directory::decode(&directory.encode()).is_err());
        // Runs that do not start at the first rank, and pages out of order.
        let mut directory = self::directory();
        directory.through_of = Runs::new([(5, 0)]);
        assert!(Directory::decode(&directory.encode()).is_err());
        let mut directory = self::directory();
        directory.pages.swap(0, 1);
        assert!(Directory::decode(&directory.encode()).is_err());
        // A span so far on that what is added to it would overflow.
        let mut directory = self::directory();
        directory.through[0] = span(u64::MAX);
        assert!(Directory::decode(&directory.encode()).is_err());
    }

    #[test]
    fn the_pages_of_a_rectangle_are_those_its_tiles_fall_in() {
        let directory = directory();
        let key = |x: u32, y: u32| TileKey { x, y };
        // Tiles 128 to 191 across are page 2, and 320 to 383 down are page 5.
        assert_eq!(key(130, 383).page(), key(2, 5));
        assert_eq!(directory.page(key(130, 383)), Some(span(600)));
        assert_eq!(directory.page(key(130, 448)), None);
        let within = |first, last| directory.pages_within(first, last);
        assert_eq!(within(key(130, 330), key(140, 340)), [span(600)]);
        assert_eq!(
            within(key(190, 380), key(193, 384)),
            [span(600), span(700), span(800)]
        );
        assert!(within(key(256, 0), key(300, 300)).is_empty());
        assert_eq!(directory.every_page().count(), 3);
    }

    #[test]
    fn a_page_reads_back_as_written() {
        let key = |x: u32, y: u32| TileKey { x, y };
        let tiles = [
            (
                key(128, 320),
                Span {
                    offset: 50,
                    length: 7,
                },
            ),
            (
                key(128, 322),
                Span {
                    offset: 57,
                    length: 0,
                },
            ),
            (
                key(129, 320),
                Span {
                    offset: 57,
                    length: 9,
                },
            ),
        ];
        let page = Page::decode(&Page::encode(&tiles)).unwrap();
        assert_eq!(page.tiles(), tiles);
        assert_eq!(page.tile(key(129, 320)), Some(tiles[2].1));
        assert_eq!(page.tile(key(128, 321)), None);
        assert_eq!(Page::decode(&Page::encode(&[])).unwrap(), Page::default());
        let stored = Page::encode(&tiles);
        assert!(Page::decode(&stored[..stored.len() - 2]).is_err());
    }

    #[test]
    fn a_tile_names_the_leaves_its_edges_end_in() {
        let mut tile = Tile::default();
        tile.edges.push(TileEdge {
            edge: 4,
            tail: 12,
            head: 31,
            forward: 500,
            backward: 600,
            length: 12.5,
            class: Class::Local,
        });
        tile.shapes.push(
            [
                Point::from_degrees(7.0, 46.0),
                Point::from_degrees(7.1, 46.1),
            ],
            [372.5, 380.0],
        );
        tile.leaves = vec![
            Leaf {
                start: 10,
                end: 20,
                block: span(0),
            },
            Leaf {
                start: 20,
                end: 30,
                block: span(10),
            },
        ];
        let read = Tile::decode(&tile.encode()).unwrap();
        assert_eq!(read.edges, tile.edges);
        assert_eq!(read.leaves, tile.leaves);
        assert_eq!(read.leaf(12), Some(span(0)));
        assert_eq!(read.leaf(20), Some(span(10)));
        // The head lies in a separator above the leaves.
        assert_eq!(read.leaf(31), None);
        assert_eq!(read.leaf(9), None);
        tile.leaves[1].start = 19;
        assert!(Tile::decode(&tile.encode()).is_err());
    }

    #[test]
    fn a_point_falls_inside_its_tile() {
        let point = Point::from_degrees(6.6323, 46.5197);
        let key = TileKey::containing(point, 14);
        let [west, south, east, north] = key.bounds(14);
        assert!(west <= point.lon() && point.lon() < east);
        assert!(south <= point.lat() && point.lat() < north);
    }
}
