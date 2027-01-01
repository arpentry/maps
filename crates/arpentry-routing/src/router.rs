//! Routes answered from an archive, a few blocks at a time.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use arpentry_io::AsyncReadAt;
use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::json;

use crate::archive::{Block, Directory, Header, Page, SNAP_BUFFER, Span, Tile, TileKey};
use crate::graph::{CLOSED, Direction};
use crate::point::{self, Point, Projection};
use crate::profile::{Class, Profile};
use crate::search::{Missing, Record, Records, Seed, Step, Unpacking, reach, search};
use crate::{Error, Result};

/// How many reads a router has in flight at once: what a Worker allows a request, whose
/// seventh connection, R2's included, waits for one of the first six to close. Asking for
/// more at once gains nothing, and holds every read's buffer at the same time.
pub const CONNECTIONS: u32 = 6;

/// What answering cost in reads: how many rounds of reads it waited for, how many reads
/// those rounds held, the bytes they brought, and how many blocks or tiles were already in
/// memory.
///
/// `waves` is what a Worker waits for: a round of twenty reads goes out in four waves of at
/// most [`CONNECTIONS`], one after the other. It is the rounds' cost more nearly than their
/// count, wherever reads are many.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reads {
    pub rounds: u32,
    pub waves: u32,
    pub reads: u32,
    pub bytes: u64,
    pub hits: u32,
}

/// A route: who travels it, how long it takes, how long it is, its line, its legs, and what
/// it cost to find.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub profile: Profile,
    /// Milliseconds: the sum of its legs', in more bits than an arc's 32, which a walk across
    /// a continent outruns.
    pub time: u64,
    /// Metres.
    pub distance: f64,
    pub points: Vec<Point>,
    /// The elevation of each point in metres, not a number where the archive does not know
    /// the ground.
    pub heights: Vec<f32>,
    /// Metres climbed and descended along the way, over the points whose ground is known.
    pub ascent: f64,
    pub descent: f64,
    /// One per stop after the first, in order: a route without a stop between its ends is
    /// one leg.
    pub legs: Vec<Leg>,
    pub reads: Reads,
}

/// The stretch of a route from one of its stops to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Leg {
    /// Milliseconds.
    pub time: u64,
    /// Metres.
    pub distance: f64,
    /// The index in the route's points of the one the leg ends on, which the next leg
    /// starts from.
    pub end: usize,
}

impl Route {
    fn new(
        profile: Profile,
        time: u64,
        distance: f64,
        line: Line,
        legs: Vec<Leg>,
        reads: Reads,
    ) -> Self {
        let (mut ascent, mut descent) = (0.0, 0.0);
        let known: Vec<f64> = line
            .heights
            .iter()
            .filter(|height| !height.is_nan())
            .map(|&height| f64::from(height))
            .collect();
        for pair in known.windows(2) {
            let rise = pair[1] - pair[0];
            if rise > 0.0 {
                ascent += rise;
            } else {
                descent -= rise;
            }
        }
        Route {
            profile,
            time,
            distance,
            points: line.points,
            heights: line.heights,
            ascent,
            descent,
            legs,
            reads,
        }
    }

    /// The route as a `GeoJSON` feature: its line, with a third coordinate where the ground is
    /// known, in metres to the decimetre the archive stores; and as properties, the profile,
    /// the time in milliseconds, the distance and the ascent and descent in metres, its legs
    /// with the index of the coordinate each ends on, and what it cost to find.
    #[must_use]
    pub fn feature(&self) -> serde_json::Value {
        let coordinates: Vec<serde_json::Value> = self
            .points
            .iter()
            .zip(&self.heights)
            .map(|(point, &height)| {
                if height.is_nan() {
                    json!([point.lon(), point.lat()])
                } else {
                    json!([
                        point.lon(),
                        point.lat(),
                        (f64::from(height) * 10.0).round() / 10.0
                    ])
                }
            })
            .collect();
        let legs: Vec<serde_json::Value> = self
            .legs
            .iter()
            .map(|leg| json!({ "time": leg.time, "distance": leg.distance, "end": leg.end }))
            .collect();
        json!({
            "type": "Feature",
            "properties": {
                "profile": self.profile.name(),
                "time": self.time,
                "distance": self.distance,
                "ascent": self.ascent.round(),
                "descent": self.descent.round(),
                "legs": legs,
                "rounds": self.reads.rounds,
                "waves": self.reads.waves,
                "reads": self.reads.reads,
                "bytes": self.reads.bytes,
                "hits": self.reads.hits,
            },
            "geometry": { "type": "LineString", "coordinates": coordinates },
        })
    }
}

/// The travel times between points, in milliseconds, as [`Router::matrix`] answers them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    size: usize,
    /// Whether each point lies near a road the profile may take. One that does not has no
    /// time to or from any other.
    pub snapped: Vec<bool>,
    /// Row by row, [`CLOSED`] where no road joins two points.
    times: Vec<u32>,
    /// What answering cost in reads.
    pub reads: Reads,
}

impl Matrix {
    /// How many points it covers.
    #[must_use]
    pub fn size(&self) -> usize {
        self.size
    }

    /// Milliseconds from one point to another, or `None` where no road joins them.
    ///
    /// # Panics
    ///
    /// If either is not one of the points.
    #[must_use]
    pub fn time(&self, from: usize, to: usize) -> Option<u32> {
        assert!(from < self.size && to < self.size, "a point of the matrix");
        let time = self.times[from * self.size + to];
        (time != CLOSED).then_some(time)
    }
}

/// The roads of a rectangle, as [`Router::area`] answers them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Area {
    pub edges: Vec<AreaEdge>,
    /// What answering cost in reads.
    pub reads: Reads,
}

/// A road of an [`Area`]: an edge of the archive's graph, as drawn from `tail` to `head`.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaEdge {
    /// The edge's number in the graph the archive was built from, the same in every area.
    pub edge: u32,
    /// Its ends, numbered as every vertex of the archive is: the same junction has the same
    /// number in every area and every edge.
    pub tail: u32,
    pub head: u32,
    /// Milliseconds from tail to head, `None` where the profile may not go that way.
    pub forward: Option<u32>,
    /// Milliseconds from head to tail, `None` where the profile may not go that way.
    pub backward: Option<u32>,
    /// Metres.
    pub length: f32,
    pub class: Class,
    /// From tail to head, both included.
    pub shape: Vec<Point>,
    /// The elevation of each point of the shape in metres, not a number where the archive
    /// does not know the ground.
    pub heights: Vec<f32>,
}

/// The climbs from a vertex, up its upward arcs and down its downward ones.
#[derive(Debug)]
struct Climbed {
    up: Vec<(u32, u32)>,
    down: Vec<(u32, u32)>,
}

impl Climbed {
    fn new(records: &impl Records, vertex: u32) -> Result<Self> {
        let fault = |Missing(rank)| Error::Format(format!("no block at hand holds rank {rank}"));
        Ok(Climbed {
            up: reach(records, vertex, Direction::Forward).map_err(fault)?,
            down: reach(records, vertex, Direction::Backward).map_err(fault)?,
        })
    }
}

/// The least weight of a path up one climb and down another, through any vertex both
/// reach: the two are ascending by vertex, so it is one walk along both.
fn meet(up: &[(u32, u32)], down: &[(u32, u32)]) -> u32 {
    let (mut i, mut j) = (0, 0);
    let mut best = CLOSED;
    while i < up.len() && j < down.len() {
        match up[i].0.cmp(&down[j].0) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                best = best.min(up[i].1.saturating_add(down[j].1));
                i += 1;
                j += 1;
            }
        }
    }
    best
}

/// How many bytes of decoded blocks a router keeps for the routes after it: those of a
/// short route, around where a reader is asking. A Worker's isolate has 128 MB for
/// everything, a deployment holds a router per profile, and a long route needs 30 to 50 MiB
/// of blocks while it runs, with the page asking every profile at once. Deployed with 16
/// MiB here, isolates ran out of memory after a few long routes, which the runtime reports
/// as a request that hung.
const KEPT_BLOCKS: usize = 2 << 20;
/// And of decoded snap tiles, which a route reads two of, or a few more far from a road.
const KEPT_TILES: usize = 1 << 20;
/// And of pages of the tile directory, which say where the tiles of an area are. A page
/// is a few KiB for some 100 km of country, and one at hand saves every route that starts
/// or ends there a round: the cheapest bytes a router keeps.
const KEPT_PAGES: usize = 1 << 20;
/// How many bytes of pieces, as stored, a matrix keeps at once while its points climb:
/// read, they take some three times that. The points of a town climb through the same few
/// pieces, but 200 across a country climb through a hundred, of a MiB and more each in
/// the planet's archives: kept together they took a process to 151 MiB and to 217,
/// where an isolate has 128. So the points climb a batch at a time.
const KEPT_CLIMBING: u64 = 8 << 20;

/// A routing archive opened over a positioned reader.
///
/// Opening reads the header, the directory and the top: two reads, of what does not grow
/// with the graph. A route then reads, each step a round of reads made at once: the pages
/// of the tile directory for its ends, where they are not at hand; the snap tiles of its
/// ends; the leaves they lie in, which the tiles name, with the pieces above them, which
/// the directory names; and the through blocks the path unpacks into. Blocks, tiles and
/// pages stay in memory for the routes after, the freshest within a budget of some 4 MB,
/// until [`forget`](Self::forget).
#[derive(Debug)]
pub struct Router<R> {
    source: Source<R>,
    header: Header,
    profile: Profile,
    directory: Directory,
    top: Block,
    opened: Reads,
    blocks: Pieces<Block>,
    tiles: Pieces<Tile>,
    pages: Pieces<Page>,
    /// The stored bytes of pieces a matrix keeps at once: [`KEPT_CLIMBING`].
    climbing: u64,
}

impl<R: AsyncReadAt> Router<R> {
    pub async fn open(source: R) -> Result<Self> {
        let mut bytes = vec![0; crate::archive::HEADER_LENGTH];
        source.read_exact_at(&mut bytes, 0).await?;
        let header = Header::decode(&bytes)?;
        let length = usize::try_from(header.directory + header.top)
            .map_err(|_| Error::Format("a directory larger than memory".into()))?;
        let mut sections = vec![0; length];
        source
            .read_exact_at(&mut sections, crate::archive::HEADER_LENGTH as u64)
            .await?;
        #[expect(clippy::cast_possible_truncation, reason = "fits, as it was allocated")]
        let (directory, top) = sections.split_at(header.directory as usize);
        let profile = *Profile::ALL
            .get(header.profile as usize)
            .ok_or_else(|| Error::Format(format!("no profile {}", header.profile)))?;
        Ok(Router {
            header,
            profile,
            directory: Directory::decode(directory)?,
            top: Block::decode(top)?,
            opened: Reads {
                rounds: 2,
                waves: 2,
                reads: 2,
                bytes: (crate::archive::HEADER_LENGTH + length) as u64,
                hits: 0,
            },
            source: Source {
                reader: source,
                data: header.data(),
            },
            blocks: Pieces::new(KEPT_BLOCKS),
            tiles: Pieces::new(KEPT_TILES),
            pages: Pieces::new(KEPT_PAGES),
            climbing: KEPT_CLIMBING,
        })
    }

    /// The same router, keeping at most so many stored bytes of pieces while the points
    /// of a matrix climb: what a test sets low, to see them climb in several batches.
    #[cfg(test)]
    pub(crate) fn keeping_while_climbing(mut self, bytes: u64) -> Self {
        self.climbing = bytes;
        self
    }

    #[must_use]
    pub fn profile(&self) -> Profile {
        self.profile
    }

    /// What opening the archive read.
    #[must_use]
    pub fn opened(&self) -> Reads {
        self.opened
    }

    /// The area of every snap tile, west, south, east and north in degrees, from the west
    /// to the east and from the north to the south: where a route can start.
    ///
    /// It reads the whole tile directory, every page of it, which no route does: for a
    /// tool that picks points to ask routes between, not for a Worker.
    pub async fn areas(&self) -> Result<Vec<[f64; 4]>> {
        let every: Vec<Span> = self.directory.every_page().collect();
        let mut keys: Vec<TileKey> = Vec::new();
        self.pages
            .each(&self.source, &every, &mut Reads::default(), |_, page| {
                keys.extend(page.tiles().iter().map(|&(key, _)| key));
            })
            .await?;
        keys.sort_unstable();
        Ok(keys
            .into_iter()
            .map(|key| key.bounds(self.header.zoom))
            .collect())
    }

    /// Drops every block, tile and page read so far, so that the next route is answered
    /// cold.
    pub fn forget(&self) {
        self.blocks.forget();
        self.tiles.forget();
        self.pages.forget();
    }

    /// The fastest route from one point to another through each of `via` in its order, or
    /// `None` where any point is too far from a road the profile may take, or no road joins
    /// two in a row.
    ///
    /// Each leg is the fastest between its two stops, found one after the other: a long leg
    /// holds tens of MiB of blocks while it is unpacked, and legs found at once would hold
    /// all of theirs together. A leg starts where the last ended, so it often finds the
    /// blocks it climbs first still in memory.
    pub async fn route(&self, from: Point, via: &[Point], to: Point) -> Result<Option<Route>> {
        let stops: Vec<Point> = std::iter::once(from)
            .chain(via.iter().copied())
            .chain(std::iter::once(to))
            .collect();
        let mut reads = Reads::default();
        let (mut time, mut distance) = (0_u64, 0.0);
        let mut line = Line::default();
        let mut legs = Vec::with_capacity(stops.len() - 1);
        for pair in stops.windows(2) {
            let Some((spent, length, drawn)) = self.leg(pair[0], pair[1], &mut reads).await? else {
                return Ok(None);
            };
            time += spent;
            distance += length;
            // The stop a leg ends on is the point the next starts from, drawn once.
            line.extend(drawn.points.into_iter().zip(drawn.heights));
            legs.push(Leg {
                time: spent,
                distance: length,
                end: line.points.len().saturating_sub(1),
            });
        }
        Ok(Some(Route::new(
            self.profile,
            time,
            distance,
            line,
            legs,
            reads,
        )))
    }

    /// The fastest way between two points, as its time in milliseconds, its length in metres
    /// and its line, or `None` where either is too far from a road or no road joins them.
    async fn leg(
        &self,
        from: Point,
        to: Point,
        reads: &mut Reads,
    ) -> Result<Option<(u64, f64, Line)>> {
        let Some([from, to]) = self.snap([from, to], reads).await? else {
            return Ok(None);
        };
        // What the search climbs from each end, its leaf and the pieces above it, read in
        // one round and kept for the whole route: the path starts and ends in them.
        let (sources, targets) = (from.sources(), to.targets());
        let climbs = self.climbs(
            (sources.iter().map(|seed| from.start(seed.vertex)))
                .chain(targets.iter().map(|seed| to.start(seed.vertex))),
        );
        let kept = self.blocks.get(&self.source, &climbs, reads).await?;
        // The blocks above a vertex hold every ancestor of it, so a record the search
        // lacks is a fault of the archive.
        let found = search(&Resident::new(&self.top, &kept), &sources, &targets).map_err(
            |Missing(rank)| Error::Format(format!("no block at hand holds rank {rank}")),
        )?;
        // Along the one edge both ends are on, where that is no slower than leaving it.
        let direct = from.direct(&to).map(u64::from);
        let found = match (found, direct) {
            (None, None) => return Ok(None),
            (Some(found), direct) if direct.is_none_or(|direct| found.weight < direct) => found,
            (_, Some(direct)) => {
                let (line, distance) = from.along(&to);
                return Ok(Some((direct, distance, line)));
            }
            (Some(found), None) => found,
        };

        // Unpacked a block at a time: each round reads the blocks holding the records the
        // path lacks, and each is unpacked into as it is decoded and dropped after, so that
        // a long route holds one block of its corridor at a time, not all of them.
        let resident = Resident::new(&self.top, &kept);
        let mut unpacking = Unpacking::new(&found.vertices);
        let mut missing = unpacking.expand(&resident, Resident::draw);
        while !missing.is_empty() {
            let spans = self.through(&missing)?;
            self.blocks
                .each(&self.source, &spans, reads, |_, block| {
                    unpacking.expand(&resident.passing(&block), Resident::draw);
                })
                .await?;
            let left = unpacking.expand(&resident, Resident::draw);
            if left == missing {
                return Err(Error::Format("a path names a rank no block holds".into()));
            }
            missing = left;
        }

        let (Some(&first), Some(&last)) = (found.vertices.first(), found.vertices.last()) else {
            return Err(Error::Format("a path without a vertex".into()));
        };
        let mut line = Line::default();
        let mut distance = from.leave(first, &mut line);
        for drawn in unpacking.edges() {
            line.extend(drawn.line);
            distance += f64::from(drawn.length);
        }
        distance += to.arrive(last, &mut line);
        Ok(Some((found.weight, distance, line)))
    }

    /// The travel time from every point to every other: what a tour is planned over.
    ///
    /// A route's search climbs from each end alone, and two climbs meet at the ancestors
    /// their ends share. So the matrix climbs once from each point, up from where it enters
    /// the graph and down from where it leaves, and joins the climbs of every pair: as many
    /// climbs as points, not as pairs. The reads are a route's first two steps for all the
    /// points at once: the snap tiles of every point in a round, and in another the leaf of
    /// every cell they lie in with the pieces above it. The pieces, which points near one
    /// another share, are kept while the points climb; a leaf passes through, dropped once
    /// the points in its cell have climbed it.
    ///
    /// The times are those [`route`](Self::route) answers, without the lines: no path is
    /// unpacked, so the matrix knows no distances.
    pub async fn matrix(&self, points: &[Point]) -> Result<Matrix> {
        let mut reads = Reads::default();
        let snaps = self.snaps(points, &mut reads).await?;
        let mut starts: Vec<Start> = snaps
            .iter()
            .flatten()
            .flat_map(|snap| {
                (snap.sources().into_iter().chain(snap.targets()))
                    .map(|seed| snap.start(seed.vertex))
            })
            .collect();
        starts.sort_unstable_by_key(|start| start.vertex);
        starts.dedup_by_key(|start| start.vertex);

        let climbed = self.climbed(&starts, &mut reads).await?;

        let join = |seeds: Vec<Seed>, up: bool| -> Vec<(u32, u32)> {
            let mut joined: Vec<(u32, u32)> = seeds
                .iter()
                .flat_map(|seed| {
                    let climbs = &climbed[&seed.vertex];
                    let reach = if up { &climbs.up } else { &climbs.down };
                    reach
                        .iter()
                        .map(move |&(vertex, weight)| (vertex, weight.saturating_add(seed.weight)))
                })
                .collect();
            joined.sort_unstable();
            joined.dedup_by_key(|&mut (vertex, _)| vertex);
            joined
        };
        let ups: Vec<Vec<(u32, u32)>> = snaps
            .iter()
            .map(|snap| {
                snap.as_ref()
                    .map_or_else(Vec::new, |snap| join(snap.sources(), true))
            })
            .collect();
        let downs: Vec<Vec<(u32, u32)>> = snaps
            .iter()
            .map(|snap| {
                snap.as_ref()
                    .map_or_else(Vec::new, |snap| join(snap.targets(), false))
            })
            .collect();
        let size = points.len();
        let mut times = vec![CLOSED; size * size];
        for from in 0..size {
            for to in 0..size {
                let (Some(a), Some(b)) = (&snaps[from], &snaps[to]) else {
                    continue;
                };
                times[from * size + to] = if from == to {
                    0
                } else {
                    let direct = a.direct(b).unwrap_or(CLOSED);
                    direct.min(meet(&ups[from], &downs[to]))
                };
            }
        }
        Ok(Matrix {
            size,
            snapped: snaps.iter().map(Option::is_some).collect(),
            times,
            reads,
        })
    }

    /// The climbs from each of these vertices, a batch of them at a time ([`batches`]),
    /// so that the pieces kept at once are a bounded part of an isolate's memory.
    async fn climbed(&self, starts: &[Start], reads: &mut Reads) -> Result<HashMap<u32, Climbed>> {
        /// Where the blocks of a climb are, from the highest down.
        fn down(climb: &[Span]) -> impl Iterator<Item = u64> + '_ {
            climb.iter().rev().map(|span| span.offset)
        }
        // What each vertex climbs through: the block that holds it, which only the
        // vertices of its cell need, and the pieces above, which many share. Those that
        // share the most climb side by side: ordered by their pieces from the top down.
        let mut below: Vec<(u32, Vec<Span>)> = starts
            .iter()
            .map(|&start| (start.vertex, self.climb(start).collect()))
            .collect();
        below.sort_by(|(_, a), (_, b)| down(a).cmp(down(b)));
        let mut climbed: HashMap<u32, Climbed> = HashMap::with_capacity(starts.len());
        let mut rest = below.as_slice();
        for count in batches(&below, self.climbing) {
            let (batch, after) = rest.split_at(count);
            self.climb_together(batch, &mut climbed, reads).await?;
            rest = after;
        }
        Ok(climbed)
    }

    /// Adds the climbs of these vertices, each with the blocks it climbs through, in two
    /// rounds of reads: the pieces above them, which vertices near one another share and
    /// which are kept while all climb; then the block of each, which passes through,
    /// dropped once its vertices have climbed it.
    async fn climb_together(
        &self,
        below: &[(u32, Vec<Span>)],
        climbed: &mut HashMap<u32, Climbed>,
        reads: &mut Reads,
    ) -> Result<()> {
        let mut above: Vec<Span> = Vec::new();
        for span in below.iter().flat_map(|(_, climb)| climb.iter().skip(1)) {
            if !above.contains(span) {
                above.push(*span);
            }
        }
        let kept = self.blocks.get(&self.source, &above, reads).await?;
        let resident = Resident::new(&self.top, &kept);
        let mut homes: Vec<Span> = Vec::new();
        for (vertex, climb) in below {
            match climb.first() {
                Some(home) if !above.contains(home) => {
                    if !homes.contains(home) {
                        homes.push(*home);
                    }
                }
                // In the top, or in a piece kept already.
                _ => {
                    climbed.insert(*vertex, Climbed::new(&resident, *vertex)?);
                }
            }
        }
        let mut fault = None;
        self.blocks
            .each(&self.source, &homes, reads, |span, block| {
                let resident = resident.passing(&block);
                for (vertex, climb) in below {
                    if climb.first() == Some(&span) {
                        match Climbed::new(&resident, *vertex) {
                            Ok(climbs) => {
                                climbed.insert(*vertex, climbs);
                            }
                            Err(error) => fault = Some(error),
                        }
                    }
                }
            })
            .await?;
        fault.map_or(Ok(()), Err)
    }

    /// The blocks a search from a vertex climbs through, lowest first: the leaf it lies
    /// in, if it lies in one, then the pieces above it.
    fn climb(&self, start: Start) -> impl Iterator<Item = Span> + '_ {
        (start.leaf.into_iter()).chain(self.directory.above(start.vertex))
    }

    /// The blocks searches from these vertices climb through, each once.
    fn climbs(&self, starts: impl Iterator<Item = Start>) -> Vec<Span> {
        let mut spans = Vec::new();
        for span in starts.flat_map(|start| self.climb(start)) {
            if !spans.contains(&span) {
                spans.push(span);
            }
        }
        spans
    }

    /// The blocks a path through these ranks unpacks into, each once: their through
    /// blocks, which hold of each vertex what a path can take and nothing else.
    fn through(&self, ranks: &[u32]) -> Result<Vec<Span>> {
        let mut spans = Vec::new();
        for &rank in ranks {
            let span = self
                .directory
                .through(rank)
                .ok_or_else(|| Error::Format(format!("no block holds rank {rank}")))?;
            if !spans.contains(&span) {
                spans.push(span);
            }
        }
        Ok(spans)
    }

    /// Finds the edge nearest each point: the tile it falls in, and where the nearest edge
    /// found there is farther than the tile's border, the tiles around it as well.
    pub(crate) async fn snap(
        &self,
        points: [Point; 2],
        reads: &mut Reads,
    ) -> Result<Option<[Snap; 2]>> {
        let mut snaps = self.snaps(&points, reads).await?.into_iter();
        let (Some(Some(from)), Some(Some(to))) = (snaps.next(), snaps.next()) else {
            return Ok(None);
        };
        Ok(Some([from, to]))
    }

    /// The edge nearest each of these points, `None` for one too far from a road the
    /// profile may take: two rounds of tiles at most, however many points, each after a
    /// round of pages where the directory's pages for them are not at hand.
    async fn snaps(&self, points: &[Point], reads: &mut Reads) -> Result<Vec<Option<Snap>>> {
        let zoom = self.header.zoom;
        let keys: Vec<TileKey> = points
            .iter()
            .map(|&point| TileKey::containing(point, zoom))
            .collect();
        let tiles = self.tiles(&keys, reads).await?;
        let mut snaps: Vec<Option<Snap>> = points
            .iter()
            .zip(tiles.chunks(1))
            .map(|(&point, tile)| nearest(point, tile))
            .collect();
        // A tile holds every edge within its buffer, so the tiles around are worth reading
        // only where nothing that near was found.
        let mut around: Vec<Vec<TileKey>> = vec![Vec::new(); points.len()];
        for (end, &point) in points.iter().enumerate() {
            let key = keys[end];
            let reach = border(point, key.bounds(zoom)) + SNAP_BUFFER;
            if snaps[end]
                .as_ref()
                .is_none_or(|snap| snap.projection.distance > reach)
            {
                for dx in -1i64..=1 {
                    for dy in -1i64..=1 {
                        let (x, y) = (i64::from(key.x) + dx, i64::from(key.y) + dy);
                        if (dx, dy) != (0, 0) && x >= 0 && y >= 0 {
                            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                            around[end].push(TileKey {
                                x: x as u32,
                                y: y as u32,
                            });
                        }
                    }
                }
            }
        }
        if around.iter().any(|keys| !keys.is_empty()) {
            let mut tiles = self.tiles(&around.concat(), reads).await?.into_iter();
            for (end, keys) in around.iter().enumerate() {
                let tiles: Vec<Option<Arc<Tile>>> = tiles.by_ref().take(keys.len()).collect();
                if let Some(snap) = nearest(points[end], &tiles)
                    && snaps[end]
                        .as_ref()
                        .is_none_or(|best| snap.projection.distance < best.projection.distance)
                {
                    snaps[end] = Some(snap);
                }
            }
        }
        Ok(snaps)
    }

    /// Every road the profile may take that passes through `bounds` -- west, south, east and
    /// north in degrees -- once each, in one round of reads once the pages of the tile
    /// directory for it are at hand, and one more to read them where they are not. Only
    /// the roads of the profile's networks are there: those a route can start or end on,
    /// each of which reaches every other of its network.
    ///
    /// A road passes through when the box around one of its segments meets `bounds`, which
    /// takes in a few that pass just beside a corner.
    pub async fn area(&self, bounds: [f64; 4]) -> Result<Area> {
        let mut reads = Reads::default();
        let (first, last) = self.corners(bounds);
        let pages = self.directory.pages_within(first, last);
        let pages = self.pages.get(&self.source, &pages, &mut reads).await?;
        let held: Vec<Span> = pages
            .iter()
            .flat_map(|page| page.tiles())
            .filter(|(key, _)| {
                (first.x..=last.x).contains(&key.x) && (first.y..=last.y).contains(&key.y)
            })
            .map(|&(_, span)| span)
            .collect();
        let tiles = self.tiles.get(&self.source, &held, &mut reads).await?;
        let mut seen = std::collections::HashSet::new();
        let mut edges = Vec::new();
        for tile in &tiles {
            for (index, edge) in tile.edges.iter().enumerate() {
                let shape = tile.shapes.get(index);
                if !passes(shape, bounds) || !seen.insert(edge.edge) {
                    continue;
                }
                let open = |weight: u32| (weight != CLOSED).then_some(weight);
                edges.push(AreaEdge {
                    edge: edge.edge,
                    tail: edge.tail,
                    head: edge.head,
                    forward: open(edge.forward),
                    backward: open(edge.backward),
                    length: edge.length,
                    class: edge.class,
                    shape: shape.to_vec(),
                    heights: tile.shapes.heights(index).to_vec(),
                });
            }
        }
        edges.sort_unstable_by_key(|edge| edge.edge);
        Ok(Area { edges, reads })
    }

    /// How many snap tiles `bounds` spans: the most [`area`](Self::area) reads for it,
    /// known before anything is read. It reads fewer where a tile has no road, over water
    /// or wilderness.
    #[must_use]
    pub fn tiles_within(&self, bounds: [f64; 4]) -> usize {
        let (first, last) = self.corners(bounds);
        let across = (last.x + 1).saturating_sub(first.x) as usize;
        let down = (last.y + 1).saturating_sub(first.y) as usize;
        across.saturating_mul(down)
    }

    /// The keys of the tiles at the north-west and south-east corners of `bounds`.
    fn corners(&self, [west, south, east, north]: [f64; 4]) -> (TileKey, TileKey) {
        let zoom = self.header.zoom;
        (
            TileKey::containing(Point::from_degrees(west, north), zoom),
            TileKey::containing(Point::from_degrees(east, south), zoom),
        )
    }

    /// The tiles with these keys, in order, `None` for a key the archive has no tile for.
    /// Those not at hand are read in one round, after a round for the pages of the tile
    /// directory that say where they are, where those are not at hand either.
    async fn tiles(&self, keys: &[TileKey], reads: &mut Reads) -> Result<Vec<Option<Arc<Tile>>>> {
        let named: Vec<Option<Span>> = keys.iter().map(|&key| self.directory.page(key)).collect();
        let pages: Vec<Span> = named.iter().flatten().copied().collect();
        let mut pages = self
            .pages
            .get(&self.source, &pages, reads)
            .await?
            .into_iter();
        let spans: Vec<Option<Span>> = (keys.iter().zip(&named))
            .map(|(&key, named)| named.and_then(|_| pages.next()?.tile(key)))
            .collect();
        let held: Vec<Span> = spans.iter().flatten().copied().collect();
        let mut tiles = self
            .tiles
            .get(&self.source, &held, reads)
            .await?
            .into_iter();
        Ok(spans
            .into_iter()
            .map(|span| span.and_then(|_| tiles.next()))
            .collect())
    }
}

/// The source of an archive, with where its blocks and tiles start.
#[derive(Debug)]
struct Source<R> {
    reader: R,
    /// Where the data section starts: the offset every [`Span`] counts from.
    data: u64,
}

/// What an archive is read in: a block, a snap tile or a page of the tile directory,
/// decoded whole from its bytes.
trait Piece: Sized {
    fn decode(bytes: &[u8]) -> Result<Self>;
    /// About how many bytes of memory it holds, decoded.
    fn size(&self) -> usize;
}

impl Piece for Block {
    fn decode(bytes: &[u8]) -> Result<Self> {
        Block::decode(bytes)
    }

    fn size(&self) -> usize {
        self.size()
    }
}

impl Piece for Tile {
    fn decode(bytes: &[u8]) -> Result<Self> {
        Tile::decode(bytes)
    }

    fn size(&self) -> usize {
        self.size()
    }
}

impl Piece for Page {
    fn decode(bytes: &[u8]) -> Result<Self> {
        Page::decode(bytes)
    }

    fn size(&self) -> usize {
        self.size()
    }
}

/// Blocks, tiles or pages decoded so far, kept for the routes after up to a budget of
/// bytes, the ones wanted least recently dropped first: what turns a second read of a span
/// into a hit, within what a Worker's isolate can hold.
#[derive(Debug)]
struct Pieces<T> {
    held: Mutex<Held<T>>,
    budget: usize,
}

/// The pieces kept, freshest first, and the bytes they hold.
#[derive(Debug)]
struct Held<T> {
    pieces: VecDeque<(u64, Arc<T>, usize)>,
    bytes: usize,
}

impl<T: Piece> Pieces<T> {
    fn new(budget: usize) -> Self {
        Pieces {
            held: Mutex::new(Held {
                pieces: VecDeque::new(),
                bytes: 0,
            }),
            budget,
        }
    }

    /// The pieces at these spans, in order: [`each`](Self::each), collected.
    ///
    /// A route keeps what it was handed for as long as it needs it, so a piece dropped from
    /// the budget while a route uses it is freed when the route is done with it.
    async fn get<R: AsyncReadAt>(
        &self,
        source: &Source<R>,
        spans: &[Span],
        reads: &mut Reads,
    ) -> Result<Vec<Arc<T>>> {
        let mut found: Vec<(Span, Arc<T>)> = Vec::with_capacity(spans.len());
        self.each(source, spans, reads, |span, piece| {
            found.push((span, piece));
        })
        .await?;
        Ok(spans
            .iter()
            .map(|span| {
                found
                    .iter()
                    .find(|(other, _)| other == span)
                    .map(|(_, piece)| Arc::clone(piece))
                    .expect("every span is held or was just read")
            })
            .collect())
    }

    /// Hands the piece at each of these spans to `f`, once each, one at a time: those at
    /// hand first, then the others as they are read and decoded, in one round, near ones
    /// joined into one read ([`runs`]), at most [`CONNECTIONS`] reads at a time, counted in
    /// `reads`.
    ///
    /// What `f` is not handed yet is held compressed, as it was read, so that a caller who
    /// drops each piece when done with it holds one decoded piece at a time. The read pieces
    /// come last in the archive first: a route unpacks down the tree, and the archive is
    /// written leaves, then pieces, a piece after those under it -- so a piece comes before
    /// the pieces and the leaves it unpacks into.
    async fn each<R: AsyncReadAt>(
        &self,
        source: &Source<R>,
        spans: &[Span],
        reads: &mut Reads,
        mut f: impl FnMut(Span, Arc<T>),
    ) -> Result<()> {
        let mut wanted: Vec<Span> = Vec::new();
        for &span in spans {
            if wanted.contains(&span) {
                continue;
            }
            let held = lock(&self.held).find(span.offset);
            match held {
                Some(piece) => {
                    reads.hits += 1;
                    f(span, piece);
                }
                None => wanted.push(span),
            }
        }
        if wanted.is_empty() {
            return Ok(());
        }
        let mut runs = runs(&wanted, GAP);
        runs.reverse();
        reads.rounds += 1;
        reads.waves += u32::try_from(runs.len())
            .expect("few reads")
            .div_ceil(CONNECTIONS);
        reads.reads += u32::try_from(runs.len()).expect("few reads");
        reads.bytes += runs.iter().map(|run| run.length).sum::<u64>();
        let mut arriving = stream::iter(runs.iter().map(|run| async move {
            #[expect(clippy::cast_possible_truncation, reason = "a run of a few spans")]
            let mut bytes = vec![0; run.length as usize];
            source
                .reader
                .read_exact_at(&mut bytes, source.data + run.offset)
                .await?;
            Ok::<_, Error>((run, bytes))
        }))
        .buffered(CONNECTIONS as usize);
        while let Some((run, bytes)) = arriving.try_next().await? {
            for &member in run.members.iter().rev() {
                let span = wanted[member];
                #[expect(clippy::cast_possible_truncation, reason = "within the run")]
                let start = (span.offset - run.offset) as usize;
                let piece = Arc::new(T::decode(&bytes[start..start + span.length as usize])?);
                lock(&self.held).keep(span.offset, Arc::clone(&piece), self.budget);
                f(span, piece);
            }
        }
        Ok(())
    }

    fn forget(&self) {
        let mut held = lock(&self.held);
        held.pieces.clear();
        held.bytes = 0;
    }
}

impl<T: Piece> Held<T> {
    /// The piece at `offset`, moved to the front for having been wanted again.
    fn find(&mut self, offset: u64) -> Option<Arc<T>> {
        let index = self.pieces.iter().position(|piece| piece.0 == offset)?;
        let piece = self.pieces.remove(index)?;
        let found = Arc::clone(&piece.1);
        self.pieces.push_front(piece);
        Some(found)
    }

    /// Keeps a piece, freshest, and drops the stalest until what is kept fits `budget`.
    fn keep(&mut self, offset: u64, piece: Arc<T>, budget: usize) {
        let size = piece.size();
        self.pieces.push_front((offset, piece, size));
        self.bytes += size;
        while self.bytes > budget {
            let Some((_, _, size)) = self.pieces.pop_back() else {
                break;
            };
            self.bytes -= size;
        }
    }
}

/// How many of these vertices climb together, batch after batch in their order, each
/// vertex given with the blocks it climbs through, lowest first: as many as keep the
/// pieces above them -- every block but a vertex's first, each counted once -- within
/// `budget` bytes as stored. A vertex whose own pieces are more than that climbs alone,
/// or with those whose pieces are among its own.
fn batches(below: &[(u32, Vec<Span>)], budget: u64) -> Vec<usize> {
    let mut counts = Vec::new();
    let (mut count, mut bytes) = (0, 0);
    let mut above: Vec<Span> = Vec::new();
    for (_, climb) in below {
        let more: Vec<Span> = (climb.iter().skip(1))
            .filter(|span| !above.contains(span))
            .copied()
            .collect();
        let added: u64 = more.iter().map(|span| u64::from(span.length)).sum();
        if count > 0 && added > 0 && bytes + added > budget {
            counts.push(count);
            count = 0;
            above.clear();
            // Against an empty batch, every piece of the vertex is one more.
            above.extend(climb.iter().skip(1));
            bytes = above.iter().map(|span| u64::from(span.length)).sum();
        } else {
            above.extend(more);
            bytes += added;
        }
        count += 1;
    }
    if count > 0 {
        counts.push(count);
    }
    counts
}

/// The widest stretch of bytes nobody asked for that one read spans to bring two pieces.
///
/// Leaves are written in the order of their ranks, so the cells a long route crosses lie
/// near each other in the archive, and reading the bytes between two of them costs less
/// than a wave. Measured on Swiss car routes of 170 km on average, cold, on archives of
/// version 5: 11.1 waves and 3.5 MB unjoined; 9.0 waves joining only spans that touch; 6.6
/// waves and 4.5 MB at 256 KiB; 5.3 and 7.3 MB at 1 MiB.
const GAP: u64 = 256 << 10;

/// One read: a range of the archive, and the spans it brings, as indices into those asked
/// for.
#[derive(Debug, PartialEq, Eq)]
struct Run {
    offset: u64,
    length: u64,
    members: Vec<usize>,
}

/// The reads that bring these spans, in as few waves of [`CONNECTIONS`] as joining spans
/// at most `gap` apart allows, reading as few bytes between them as that takes.
///
/// Spans that touch are always joined: it costs nothing. Beyond that a join is worth its
/// bytes only where it saves a wave, so the narrowest gaps are joined until the reads fit
/// the fewest waves they can, and no further.
fn runs(spans: &[Span], gap: u64) -> Vec<Run> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by_key(|&index| spans[index].offset);
    let end = |index: usize| spans[index].offset + u64::from(spans[index].length);
    // The bytes between each span and the next, by offset.
    let gaps: Vec<u64> = order
        .windows(2)
        .map(|pair| spans[pair[1]].offset.saturating_sub(end(pair[0])))
        .collect();
    let mut narrowest: Vec<usize> = (0..gaps.len()).filter(|&i| gaps[i] <= gap).collect();
    narrowest.sort_by_key(|&i| gaps[i]);
    let connections = CONNECTIONS as usize;
    let fewest = spans.len() - narrowest.len();
    let worth = spans
        .len()
        .saturating_sub(fewest.div_ceil(connections) * connections);
    let free = narrowest.iter().filter(|&&i| gaps[i] == 0).count();
    let mut joined = vec![false; gaps.len()];
    for &i in &narrowest[..worth.max(free)] {
        joined[i] = true;
    }
    let mut runs: Vec<Run> = Vec::new();
    for (position, &index) in order.iter().enumerate() {
        let span = spans[index];
        match runs.last_mut() {
            Some(run) if position > 0 && joined[position - 1] => {
                run.length = run.length.max(end(index) - run.offset);
                run.members.push(index);
            }
            _ => runs.push(Run {
                offset: span.offset,
                length: u64::from(span.length),
                members: vec![index],
            }),
        }
    }
    runs
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The records at hand at one moment of a route: the top, the blocks kept for the whole
/// route -- the leaves of its ends and the pieces above them, which its search climbs --
/// and the one block passing
/// through while the path is unpacked into it.
#[derive(Debug, Clone, Copy)]
struct Resident<'a> {
    top: &'a Block,
    kept: &'a [Arc<Block>],
    passing: Option<&'a Block>,
}

impl<'a> Resident<'a> {
    fn new(top: &'a Block, kept: &'a [Arc<Block>]) -> Self {
        Resident {
            top,
            kept,
            passing: None,
        }
    }

    /// The same, with `block` passing through.
    fn passing(self, block: &'a Block) -> Self {
        Resident {
            passing: Some(block),
            ..self
        }
    }

    /// The block a record's `source` names: zero for the top, then the blocks kept in the
    /// order they were read, then the one passing.
    fn block(&self, source: u32) -> &Block {
        match source as usize {
            0 => self.top,
            index if index <= self.kept.len() => &self.kept[index - 1],
            _ => self.passing.expect("a source names a block at hand"),
        }
    }

    /// An edge of the path as it is travelled, copied out of the block that holds it.
    fn draw(&self, step: Step) -> Drawn {
        let block = self.block(step.source);
        let edge = step.edge as usize;
        let mut line: Vec<(Point, f32)> = block.line(edge).collect();
        if !step.upward {
            line.reverse();
        }
        Drawn {
            line,
            length: block.length(edge),
        }
    }
}

impl Records for Resident<'_> {
    fn record(&self, vertex: u32) -> Option<Record<'_>> {
        let source = |index: usize| u32::try_from(index).expect("few blocks");
        self.top
            .record(vertex, 0)
            .or_else(|| {
                self.kept
                    .iter()
                    .enumerate()
                    .find_map(|(index, block)| block.record(vertex, source(index + 1)))
            })
            .or_else(|| {
                self.passing
                    .and_then(|block| block.record(vertex, source(self.kept.len() + 1)))
            })
    }
}

/// An edge of a route as it is travelled: its points with their elevations, and its length
/// in metres. Owned, so that the block it was drawn from can go.
#[derive(Debug)]
struct Drawn {
    line: Vec<(Point, f32)>,
    length: f32,
}

/// A route's line as it is drawn: points, and the elevation of each.
#[derive(Debug, Default)]
struct Line {
    points: Vec<Point>,
    heights: Vec<f32>,
}

impl Line {
    /// Appends points, leaving out one that repeats the last.
    fn extend(&mut self, more: impl IntoIterator<Item = (Point, f32)>) {
        for (point, height) in more {
            if self.points.last() != Some(&point) {
                self.points.push(point);
                self.heights.push(height);
            }
        }
    }

    /// The length of the line from its point `start` on, in metres.
    fn length_from(&self, start: usize) -> f64 {
        point::length(&self.points[start..])
    }
}

/// Where a search starts: a vertex, and the block of the leaf cell it lies in, `None` for
/// a vertex of a separator above the leaves.
#[derive(Debug, Clone, Copy)]
struct Start {
    vertex: u32,
    leaf: Option<Span>,
}

/// Where a route starts or ends: an edge, its shape as drawn, and the point on it.
#[derive(Debug, Clone)]
pub(crate) struct Snap {
    tail: u32,
    head: u32,
    /// The leaves the tail and the head lie in, as the edge's tile names them.
    leaves: [Option<Span>; 2],
    forward: u32,
    backward: u32,
    shape: Vec<Point>,
    heights: Vec<f32>,
    projection: Projection,
    /// The share of the edge's length before the point.
    along: f64,
    /// The point on the edge, and its elevation.
    point: Point,
    height: f32,
}

impl Snap {
    fn share(weight: u32, fraction: f64) -> u32 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a fraction of a weight that fits"
        )]
        let share = (f64::from(weight) * fraction).round() as u32;
        share
    }

    /// Where a route from this point enters the graph, and at what cost.
    pub(crate) fn sources(&self) -> Vec<Seed> {
        let mut seeds = Vec::new();
        if self.forward != CLOSED {
            seeds.push(Seed {
                vertex: self.head,
                weight: Self::share(self.forward, 1.0 - self.along),
            });
        }
        if self.backward != CLOSED {
            seeds.push(Seed {
                vertex: self.tail,
                weight: Self::share(self.backward, self.along),
            });
        }
        seeds
    }

    /// Where a route to this point leaves the graph, and at what cost.
    pub(crate) fn targets(&self) -> Vec<Seed> {
        let mut seeds = Vec::new();
        if self.forward != CLOSED {
            seeds.push(Seed {
                vertex: self.tail,
                weight: Self::share(self.forward, self.along),
            });
        }
        if self.backward != CLOSED {
            seeds.push(Seed {
                vertex: self.head,
                weight: Self::share(self.backward, 1.0 - self.along),
            });
        }
        seeds
    }

    /// Where a search from one of the edge's ends starts.
    fn start(&self, vertex: u32) -> Start {
        let leaf = self.leaves[usize::from(vertex != self.tail)];
        Start { vertex, leaf }
    }

    fn same_edge(&self, other: &Snap) -> bool {
        (self.tail, self.head, &self.shape) == (other.tail, other.head, &other.shape)
    }

    /// The cost of staying on the edge to reach `to`, where both lie on it.
    pub(crate) fn direct(&self, to: &Snap) -> Option<u32> {
        if !self.same_edge(to) {
            return None;
        }
        let (weight, share) = if to.along >= self.along {
            (self.forward, to.along - self.along)
        } else {
            (self.backward, self.along - to.along)
        };
        (weight != CLOSED).then(|| Self::share(weight, share))
    }

    /// The points of the shape from `start` to `end`, with their elevations.
    fn stretch(
        &self,
        range: std::ops::Range<usize>,
    ) -> impl DoubleEndedIterator<Item = (Point, f32)> {
        self.shape[range.clone()]
            .iter()
            .copied()
            .zip(self.heights[range].iter().copied())
    }

    /// The line and length along the edge from this point to `to`, both on it.
    fn along(&self, to: &Snap) -> (Line, f64) {
        let (a, b) = (self.position(), to.position());
        let mut line = Line::default();
        line.extend([(self.point, self.height)]);
        if b >= a {
            line.extend(self.stretch(self.projection.segment + 1..to.projection.segment + 1));
        } else {
            line.extend(
                self.stretch(to.projection.segment + 1..self.projection.segment + 1)
                    .rev(),
            );
        }
        line.extend([(to.point, to.height)]);
        let distance = line.length_from(0);
        (line, distance)
    }

    fn position(&self) -> (usize, u64) {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let along = (self.projection.along * 1e9) as u64;
        (self.projection.segment, along)
    }

    /// Appends the line from the point to the vertex the route leaves the edge by, and
    /// returns its length.
    fn leave(&self, vertex: u32, line: &mut Line) -> f64 {
        let start = line.points.len();
        line.extend([(self.point, self.height)]);
        let segment = self.projection.segment;
        if vertex == self.head {
            line.extend(self.stretch(segment + 1..self.shape.len()));
        } else {
            line.extend(self.stretch(0..segment + 1).rev());
        }
        line.length_from(start)
    }

    /// Appends the line from the vertex the route reaches the edge by to the point, and
    /// returns its length.
    fn arrive(&self, vertex: u32, line: &mut Line) -> f64 {
        let start = line.points.len().saturating_sub(1);
        let segment = self.projection.segment;
        if vertex == self.tail {
            line.extend(self.stretch(0..segment + 1));
        } else {
            line.extend(self.stretch(segment + 1..self.shape.len()).rev());
        }
        line.extend([(self.point, self.height)]);
        line.length_from(start)
    }
}

/// Whether the box around some segment of a line meets `bounds`.
fn passes(line: &[Point], [west, south, east, north]: [f64; 4]) -> bool {
    line.windows(2).any(|pair| {
        let (a, b) = (pair[0], pair[1]);
        a.lon().max(b.lon()) >= west
            && a.lon().min(b.lon()) <= east
            && a.lat().max(b.lat()) >= south
            && a.lat().min(b.lat()) <= north
    })
}

/// The edge nearest a point among some tiles' edges.
fn nearest(point: Point, tiles: &[Option<Arc<Tile>>]) -> Option<Snap> {
    let mut best: Option<Snap> = None;
    for tile in tiles.iter().flatten() {
        for (index, edge) in tile.edges.iter().enumerate() {
            let shape = tile.shapes.get(index);
            let Some(projection) = point::project(point, shape) else {
                continue;
            };
            if best
                .as_ref()
                .is_some_and(|best| best.projection.distance <= projection.distance)
            {
                continue;
            }
            let segment = projection.segment;
            let on = point::between(shape[segment], shape[segment + 1], projection.along);
            let before = point::length(&shape[..=segment]) + shape[segment].distance(on);
            let along = if edge.length > 0.0 {
                (before / f64::from(edge.length)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let heights = tile.shapes.heights(index);
            #[expect(clippy::cast_possible_truncation, reason = "an elevation")]
            let fraction = projection.along as f32;
            let height = heights[segment] + (heights[segment + 1] - heights[segment]) * fraction;
            best = Some(Snap {
                tail: edge.tail,
                head: edge.head,
                leaves: [tile.leaf(edge.tail), tile.leaf(edge.head)],
                forward: edge.forward,
                backward: edge.backward,
                shape: shape.to_vec(),
                heights: heights.to_vec(),
                projection,
                along,
                point: on,
                height,
            });
        }
    }
    best
}

/// How far a point is from the nearest border of a tile, in metres.
fn border(point: Point, [west, south, east, north]: [f64; 4]) -> f64 {
    let scale = point.lat().to_radians().cos();
    let dx = (point.lon() - west).min(east - point.lon()) * scale * point::METRES_PER_DEGREE;
    let dy = (point.lat() - south).min(north - point.lat()) * point::METRES_PER_DEGREE;
    dx.min(dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A piece of a given size, which is all a budget sees of one.
    struct Weighed(usize);

    impl Piece for Weighed {
        fn decode(_: &[u8]) -> Result<Self> {
            unreachable!("made whole by the test")
        }

        fn size(&self) -> usize {
            self.0
        }
    }

    /// Spans of 10 bytes, each starting where the list says.
    fn spans(offsets: &[u64]) -> Vec<Span> {
        offsets
            .iter()
            .map(|&offset| Span { offset, length: 10 })
            .collect()
    }

    fn members(runs: &[Run]) -> Vec<Vec<usize>> {
        runs.iter().map(|run| run.members.clone()).collect()
    }

    #[test]
    fn spans_that_touch_are_read_together_and_others_apart_within_a_wave() {
        // In no order; 0 and 30 touch the spans after them, 100 lies 50 bytes past 40.
        let runs = runs(&spans(&[100, 10, 0, 30, 40]), 1000);
        assert_eq!(members(&runs), [vec![2, 1], vec![3, 4], vec![0]]);
        assert_eq!((runs[0].offset, runs[0].length), (0, 20));
        assert_eq!((runs[2].offset, runs[2].length), (100, 10));
    }

    #[test]
    fn the_narrowest_gaps_are_joined_until_the_reads_fit_a_wave() {
        // Eight reads are two waves; joining the two narrowest gaps makes them one.
        let offsets = [0, 100, 150, 300, 400, 415, 600, 700];
        let runs = runs(&spans(&offsets), 1000);
        assert_eq!(runs.len(), CONNECTIONS as usize);
        assert_eq!(members(&runs)[1], [1, 2]);
        assert_eq!(members(&runs)[3], [4, 5]);
        // Bytes between the spans of a run are read, and only theirs.
        assert_eq!((runs[1].offset, runs[1].length), (100, 60));
    }

    #[test]
    fn no_gap_wider_than_allowed_is_joined_even_to_save_a_wave() {
        let offsets: Vec<u64> = (0..8).map(|i| i * 1000).collect();
        assert_eq!(runs(&spans(&offsets), 500).len(), 8);
        // Where only some gaps may be joined, joining them all still saves no wave, so
        // none is.
        let offsets = [
            0, 100, 1000, 2000, 3000, 4000, 5000, 6000, 7000, 8000, 9000, 10_000, 11_000, 12_000,
        ];
        assert_eq!(runs(&spans(&offsets), 500).len(), offsets.len());
    }

    #[test]
    fn points_climb_together_while_the_pieces_above_them_fit() {
        // Each vertex with its own block, then the pieces above it, of 10 bytes each: two
        // under piece 100, two under 200 and 300, one in the top, one under 400.
        let climbs: Vec<(u32, Vec<Span>)> = [
            vec![1, 100],
            vec![2, 100],
            vec![3, 200, 300],
            vec![4, 200, 300],
            vec![],
            vec![5, 400],
        ]
        .iter()
        .zip(0..)
        .map(|(offsets, vertex)| (vertex, spans(offsets)))
        .collect();
        // All at once where everything fits; a piece shared is counted once.
        assert_eq!(batches(&climbs, 40), [6]);
        assert_eq!(batches(&climbs, 30), [5, 1]);
        assert_eq!(batches(&climbs, 20), [2, 3, 1]);
        // A vertex whose pieces alone are past the budget still climbs, with those that
        // add nothing to it.
        assert_eq!(batches(&climbs, 10), [2, 3, 1]);
        assert_eq!(batches(&climbs, 0), [2, 3, 1]);
        assert!(batches(&[], 10).is_empty());
    }

    #[test]
    fn what_is_kept_fits_the_budget_and_the_least_wanted_goes_first() {
        let mut held = Held {
            pieces: VecDeque::new(),
            bytes: 0,
        };
        held.keep(0, Arc::new(Weighed(40)), 100);
        held.keep(1, Arc::new(Weighed(40)), 100);
        // Wanted again, so 1 is now the stalest.
        assert!(held.find(0).is_some());
        held.keep(2, Arc::new(Weighed(40)), 100);
        assert_eq!(held.bytes, 80);
        assert!(held.find(1).is_none());
        assert!(held.find(0).is_some() && held.find(2).is_some());
    }
}
