//! Tracing the contours of a grid with marching squares.
//!
//! Ported from `ContourTracer.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use geo::coordinate_position::{CoordPos, CoordinatePosition};
use geo::{Area, Coord, LineString, Polygon, Relate};

use crate::Grid;

/// Traces the contour lines of a grid at each of the given levels with the marching squares
/// algorithm, one list of lines per level in the order given. Contours that reach the edge
/// of the grid are left open there.
///
/// All the levels are traced in one sweep of the grid, so tracing a hundred costs the sweep
/// once and the contours themselves, where tracing them one call at a time would sweep the
/// grid a hundred times. A map asks for every level between the lowest and the highest
/// sample -- see [`Grid::range`] -- at the interval its zoom calls for.
///
/// Coordinates are in grid space: the sample at `(x, y)` sits at `(x, y)`, so the contours
/// of a grid of `width` by `height` samples span `[0, width - 1]` by `[0, height - 1]`.
/// Mapping them onto a tile is one `map_coords` on the result.
///
/// Every contour keeps the ground at or above its level on its right, so a line can be
/// labelled and a ring tells its inside from its outside: with `y` pointing up, a ring
/// around high ground winds clockwise.
///
/// # Example
///
/// ```
/// use arpentry_dem::{Grid, contour_lines};
///
/// let grid = Grid::from_vec(3, 3, vec![
///     0.0, 0.0, 0.0,
///     0.0, 1.0, 0.0,
///     0.0, 0.0, 0.0,
/// ]);
/// let [low, high] = <[_; 2]>::try_from(contour_lines(&grid, &[0.5, 2.0])).unwrap();
/// assert_eq!(low.len(), 1);
/// assert!(low[0].is_closed());
/// assert!(high.is_empty());
/// ```
#[must_use]
pub fn contour_lines(grid: &Grid, levels: &[f64]) -> Vec<Vec<LineString<f64>>> {
    sweep(grid, levels, false)
        .iter()
        .map(|segments| merge(segments))
        .collect()
}

/// Traces the areas of a grid at or above each of the given levels as polygons, one list
/// per level in the order given. Contours that reach the edge of the grid are closed along
/// it, and rings nested inside one another are assembled into polygons with holes, so an
/// island in a lake comes out as a polygon of its own.
///
/// Coordinates, orientation and the cost of many levels are those of [`contour_lines`]:
/// the shell of a polygon winds clockwise with `y` pointing up, and its holes the other
/// way.
#[must_use]
pub fn contour_polygons(grid: &Grid, levels: &[f64]) -> Vec<Vec<Polygon<f64>>> {
    sweep(grid, levels, true)
        .iter()
        .map(|segments| nest(merge(segments)))
        .collect()
}

/// Collects the contour segments of every level in one pass over the cells of the grid,
/// one list per level in the order given. `close` asks for the segments that close the
/// contours along the edges of the grid.
///
/// A cell only has segments for the levels it straddles -- some corner at or above, some
/// below -- and, on the border of the grid when closing, for every level some corner
/// reaches, since it then carries a piece of the edge. Every other level is skipped
/// without looking at the cell, which is what makes the sweep cost the same whether it
/// traces one level or a hundred.
fn sweep(grid: &Grid, levels: &[f64], close: bool) -> Vec<Vec<Segment>> {
    let mut segments: Vec<Vec<Segment>> = vec![Vec::new(); levels.len()];
    let (width, height) = (grid.width(), grid.height());
    if width < 2 || height < 2 || levels.is_empty() {
        return segments;
    }

    // Sorted, so that the levels a cell straddles are one run.
    let mut order: Vec<usize> = (0..levels.len()).collect();
    order.sort_by(|&a, &b| levels[a].total_cmp(&levels[b]));
    let sorted: Vec<f64> = order.iter().map(|&i| levels[i]).collect();

    let tracer = Tracer { grid };
    let values = grid.values();
    for y in 0..height - 1 {
        let upper = &values[y * width..(y + 1) * width];
        let lower = &values[(y + 1) * width..(y + 2) * width];
        for x in 0..width - 1 {
            let corners = [upper[x], lower[x], lower[x + 1], upper[x + 1]];
            let (mut lowest, mut highest, mut no_data) = (f64::INFINITY, f64::NEG_INFINITY, false);
            for corner in corners {
                if corner.is_nan() {
                    no_data = true;
                } else {
                    lowest = lowest.min(corner);
                    highest = highest.max(corner);
                }
            }
            // A corner that is no data is below every level, and a cell on the border
            // closes every level it reaches along the edge of the grid.
            let border = close && (x == 0 || y == 0 || x == width - 2 || y == height - 2);
            let first = if no_data || border {
                0
            } else {
                sorted.partition_point(|&level| level <= lowest)
            };
            let last = sorted.partition_point(|&level| level <= highest);
            for k in first..last {
                tracer.trace_cell(sorted[k], corners, x, y, close, &mut segments[order[k]]);
            }
        }
    }
    segments
}

/// The marching squares walk over the cells of a grid.
struct Tracer<'a> {
    grid: &'a Grid,
}

/// How far a crossing is kept away from the corners of a cell.
///
/// A crossing that lands exactly on a corner belongs to both contours that meet there,
/// which merges them into a single self-touching ring that no longer bounds a valid
/// polygon. The offset is far below the resolution at which contours are ever rendered.
const EPSILON: f64 = 1e-10;

/// The corners of a cell, as offsets from its origin sample, in clockwise order when `y`
/// points up. Edge `i` of the cell runs from corner `i - 1` to corner `i`; the walk below
/// relies on that alignment to tell which edge a segment follows from the vertex it ends on.
const CORNERS: [(usize, usize); 4] = [(0, 0), (0, 1), (1, 1), (1, 0)];

/// A piece of contour, oriented with the higher ground on its right.
type Segment = [Coord<f64>; 2];

/// A vertex of the walk around a cell: either a corner of the cell that lies at or above
/// the level, or the point where the contour crosses one of its edges. In both cases `edge`
/// is the edge of the cell that ends on the vertex, which is the edge a segment arriving
/// there runs along.
#[derive(Clone, Copy)]
struct Vertex {
    coord: Coord<f64>,
    edge: usize,
    crossing: bool,
}

impl Tracer<'_> {
    /// Walks the boundary of a single cell clockwise and emits the contour segments it
    /// carries.
    ///
    /// The walk visits, for each edge in turn, the point where the contour crosses it (when
    /// its two corners straddle the level) and then the corner it ends on (when that corner
    /// is at or above the level). Consecutive vertices of the walk are joined: two crossings
    /// are joined by a piece of the contour itself, and everything else by a segment running
    /// along an edge of the cell. The latter only matter where a cell edge is also an edge of
    /// the grid, and only when the contour is being closed into rings; elsewhere they are
    /// interior to a contour band and would cancel out against the neighbouring cell.
    ///
    /// Visiting the corners in a fixed rotation also settles the ambiguity of a saddle cell,
    /// where two opposite corners lie above the level: the walk always joins them, cutting
    /// the two corners below apart rather than the other way round.
    fn trace_cell(
        &self,
        level: f64,
        corners: [f64; 4],
        x: usize,
        y: usize,
        close: bool,
        segments: &mut Vec<Segment>,
    ) {
        let inside = corners.map(|corner| corner >= level);

        // At most six: a saddle has four crossings and two corners.
        let mut vertices = [Vertex {
            coord: Coord::zero(),
            edge: 0,
            crossing: false,
        }; 6];
        let mut count = 0;
        for i in 0..4 {
            let previous = (i + 3) % 4;
            if inside[previous] != inside[i] {
                vertices[count] = Vertex {
                    coord: crossing(level, corners, x, y, previous, i),
                    edge: i,
                    crossing: true,
                };
                count += 1;
            }
            if inside[i] {
                vertices[count] = Vertex {
                    coord: corner(x, y, i),
                    edge: i,
                    crossing: false,
                };
                count += 1;
            }
        }

        for i in 0..count {
            let from = vertices[i];
            let to = vertices[(i + 1) % count];
            if (from.crossing && to.crossing) || (close && self.on_grid_edge(to.edge, x, y)) {
                segments.push([from.coord, to.coord]);
            }
        }
    }

    /// Whether the given edge of the cell at `(x, y)` is also an edge of the grid.
    fn on_grid_edge(&self, edge: usize, x: usize, y: usize) -> bool {
        let from = CORNERS[(edge + 3) % 4];
        let to = CORNERS[edge];
        if from.0 == to.0 {
            let column = x + from.0;
            column == 0 || column == self.grid.width() - 1
        } else {
            let row = y + from.1;
            row == 0 || row == self.grid.height() - 1
        }
    }
}

/// The point where the level crosses the edge between two corners of the cell at `(x, y)`,
/// interpolated linearly between their elevations.
///
/// The corner nearer the origin of the cell is always taken first, whichever way the walk
/// runs over the edge. Two cells sharing an edge have to place their crossing at the very
/// same coordinate, and interpolating from one end or the other gives results that differ
/// in the last bits, which is enough to leave the merged contour open.
///
/// A corner that is not a number counts as below the level, and the crossing next to it is
/// placed halfway: there is nothing to interpolate towards.
fn crossing(
    level: f64,
    corners: [f64; 4],
    x: usize,
    y: usize,
    from: usize,
    to: usize,
) -> Coord<f64> {
    let (near, far) = if distance(from) <= distance(to) {
        (from, to)
    } else {
        (to, from)
    };
    let (x1, y1) = (x + CORNERS[near].0, y + CORNERS[near].1);
    let (x2, y2) = (x + CORNERS[far].0, y + CORNERS[far].1);
    let t = (level - corners[near]) / (corners[far] - corners[near]);
    let t = if t.is_nan() {
        0.5
    } else {
        t.clamp(EPSILON, 1.0 - EPSILON)
    };
    Coord {
        x: x1 as f64 + t * (x2 as f64 - x1 as f64),
        y: y1 as f64 + t * (y2 as f64 - y1 as f64),
    }
}

/// Corner `i` of the cell at `(x, y)`.
fn corner(x: usize, y: usize, i: usize) -> Coord<f64> {
    Coord {
        x: (x + CORNERS[i].0) as f64,
        y: (y + CORNERS[i].1) as f64,
    }
}

/// The distance of a corner from the origin sample of its cell, in edges.
fn distance(corner: usize) -> usize {
    CORNERS[corner].0 + CORNERS[corner].1
}

/// A coordinate as a key: two crossings are the same vertex only when they are the same
/// bits, which is what [`crossing`] guarantees for the two cells sharing an edge.
fn key(coord: Coord<f64>) -> (u64, u64) {
    (coord.x.to_bits(), coord.y.to_bits())
}

/// What the segments say about a coordinate: how many end there, how many leave it, and
/// the first of those.
#[derive(Debug, Default, Clone, Copy)]
struct Junction {
    incoming: u32,
    outgoing: u32,
    first: usize,
}

/// Hashes the bits of a coordinate by multiplying them, which is all the corners of a
/// grid need. The standard hasher guards against keys chosen to collide, and pays for it
/// on every one of the hundreds of thousands of segments a grid produces.
#[derive(Debug, Default)]
struct CoordHasher(u64);

impl Hasher for CoordHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, word: u64) {
        // By an odd number with no pattern to its bits, the golden ratio's; then the high half,
        // where the product mixes, over the low one, where a table looks.
        self.0 = (self.0 ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 ^= self.0 >> 32;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

/// Joins the segments into the longest possible lines.
///
/// Every segment is oriented the same way, so a vertex where one contour passes through
/// has exactly one segment arriving and one leaving, and a chain is followed by leaving
/// the way the segment points. A chain starts wherever that is not the case -- the edge of
/// the grid, in practice -- and what is left once those are walked is closed rings, which
/// are walked from wherever they are picked up.
///
/// A vertex where two segments met is kept even where they were collinear; only a vertex
/// repeating the one before it is dropped.
fn merge(segments: &[Segment]) -> Vec<LineString<f64>> {
    // Every segment ends at a junction another one starts from, so there are about as
    // many junctions as segments.
    let mut junctions: HashMap<(u64, u64), Junction, BuildHasherDefault<CoordHasher>> =
        HashMap::with_capacity_and_hasher(segments.len(), BuildHasherDefault::default());
    for (i, [from, to]) in segments.iter().enumerate() {
        let leaving = junctions.entry(key(*from)).or_default();
        if leaving.outgoing == 0 {
            leaving.first = i;
        }
        leaving.outgoing += 1;
        junctions.entry(key(*to)).or_default().incoming += 1;
    }
    let passes_through = |coord: Coord<f64>| {
        junctions
            .get(&key(coord))
            .is_some_and(|junction| junction.incoming == 1 && junction.outgoing == 1)
    };

    let mut used = vec![false; segments.len()];
    let mut lines = Vec::new();
    let mut walk = |start: usize, used: &mut Vec<bool>| {
        let mut coords = vec![segments[start][0], segments[start][1]];
        used[start] = true;
        loop {
            let last = *coords.last().expect("a chain has at least two coordinates");
            if !passes_through(last) {
                break;
            }
            let next = junctions[&key(last)].first;
            if used[next] {
                break;
            }
            used[next] = true;
            let to = segments[next][1];
            if to != last {
                coords.push(to);
            }
        }
        if coords.len() >= 2 {
            lines.push(LineString::new(coords));
        }
    };

    // Chains first, from the vertices no chain passes through; then the rings.
    for (i, [from, _]) in segments.iter().enumerate() {
        if !used[i] && !passes_through(*from) {
            walk(i, &mut used);
        }
    }
    for i in 0..segments.len() {
        if !used[i] {
            walk(i, &mut used);
        }
    }
    lines
}

/// Assembles closed contour rings into polygons.
///
/// A ring can only ever be a hole of a larger ring, so the rings are taken from the largest
/// to the smallest: each one becomes a shell and claims the rings it directly contains as
/// its holes. A ring nested inside one of those holes is left behind and becomes a shell of
/// its own on a later pass, which is what makes an island in a lake come out as a separate
/// polygon.
///
/// A line that did not close, or closed on fewer than three distinct vertices, bounds
/// nothing and is dropped.
fn nest(rings: Vec<LineString<f64>>) -> Vec<Polygon<f64>> {
    let mut candidates: Vec<(f64, LineString<f64>)> = rings
        .into_iter()
        .filter(|ring| ring.is_closed() && ring.0.len() >= 4)
        .map(|ring| (Polygon::new(ring.clone(), Vec::new()).unsigned_area(), ring))
        .collect();
    // Ascending, so that the largest is popped first.
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut polygons = Vec::new();
    while let Some((_, shell)) = candidates.pop() {
        let shell = Polygon::new(shell, Vec::new());
        let mut holes: Vec<Polygon<f64>> = Vec::new();
        // Largest first, so that a ring inside a hole meets the hole before the shell.
        for i in (0..candidates.len()).rev() {
            let candidate = &candidates[i].1;
            if encloses(&shell, candidate) && !holes.iter().any(|hole| encloses(hole, candidate)) {
                holes.push(Polygon::new(candidates.remove(i).1, Vec::new()));
            }
        }
        let holes = holes.into_iter().map(|hole| hole.into_inner().0).collect();
        polygons.push(Polygon::new(shell.into_inner().0, holes));
    }
    polygons
}

/// Whether one contour ring encloses another.
///
/// Two contours of the same level never cross: they are the level sets of one surface, so
/// one either lies wholly inside the other or wholly outside it. That makes the question
/// decidable from a single point, where the general answer nodes both rings against each
/// other to find intersections that cannot be there. On a tile of alpine contours that
/// machinery is most of the cost of assembling the polygons.
///
/// A point of the inner ring can still land exactly on the outer one, which happens where
/// two contours meet at a saddle, and a point on the boundary says nothing about the ring
/// it belongs to. There the general answer is asked for after all.
fn encloses(outer: &Polygon<f64>, inner: &LineString<f64>) -> bool {
    match outer.coordinate_position(&inner.0[0]) {
        CoordPos::Inside => true,
        CoordPos::Outside => false,
        CoordPos::OnBoundary => outer
            .relate(&Polygon::new(inner.clone(), Vec::new()))
            .is_contains(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_oriented_segments_into_a_ring() {
        let c = |x: f64, y: f64| Coord { x, y };
        let segments = vec![
            [c(0.0, 0.0), c(1.0, 0.0)],
            [c(1.0, 1.0), c(0.0, 1.0)],
            [c(1.0, 0.0), c(1.0, 1.0)],
            [c(0.0, 1.0), c(0.0, 0.0)],
        ];
        let lines = merge(&segments);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].is_closed());
        assert_eq!(lines[0].0.len(), 5);
    }

    #[test]
    fn merges_a_chain_and_leaves_its_ends_open() {
        let c = |x: f64, y: f64| Coord { x, y };
        let segments = vec![
            [c(1.0, 0.0), c(2.0, 0.0)],
            [c(0.0, 0.0), c(1.0, 0.0)],
            [c(5.0, 5.0), c(6.0, 6.0)],
        ];
        let mut lines = merge(&segments);
        lines.sort_by(|a, b| a.0[0].x.total_cmp(&b.0[0].x));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].0, vec![c(0.0, 0.0), c(1.0, 0.0), c(2.0, 0.0)]);
        assert_eq!(lines[1].0, vec![c(5.0, 5.0), c(6.0, 6.0)]);
    }

    #[test]
    fn nan_is_below_every_level() {
        let grid = Grid::from_vec(
            3,
            3,
            vec![
                f64::NAN,
                f64::NAN,
                f64::NAN,
                f64::NAN,
                1.0,
                f64::NAN,
                f64::NAN,
                f64::NAN,
                f64::NAN,
            ],
        );
        let rings = contour_lines(&grid, &[0.5]).remove(0);
        assert_eq!(rings.len(), 1);
        assert!(rings[0].is_closed());
        assert!(
            rings[0]
                .0
                .iter()
                .all(|c| c.x.is_finite() && c.y.is_finite())
        );
    }

    #[test]
    fn empty_and_single_sample_grids_have_no_contours() {
        assert!(contour_lines(&Grid::new(0, 0), &[0.0])[0].is_empty());
        assert!(contour_polygons(&Grid::new(1, 1), &[0.0])[0].is_empty());
        assert!(contour_polygons(&Grid::new(5, 1), &[-1.0])[0].is_empty());
        assert!(contour_lines(&Grid::new(5, 5), &[]).is_empty());
    }
}
