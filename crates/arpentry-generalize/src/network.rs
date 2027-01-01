//! Lines drawn as a network at a small scale: two lines running side by side drawn as one,
//! and a line followed through the places where it meets others.
//!
//! At a large scale a road is the ways it is mapped as, and that is what it should be drawn
//! as. At a small scale those ways are wrong in two ways at once. The two carriageways of a
//! motorway, a few dozen metres apart, are one line drawn twice, a hair thicker than it should
//! be and at twice the cost. And a road stops wherever a way does -- at every interchange, at
//! every fork -- so a motorway across a continent is a few hundred pieces that a reader takes
//! for a few hundred roads. [`collapse_parallel`] answers the first and [`strokes`] the second.

use std::collections::HashMap;

use geo::line_measures::{Euclidean, Length};
use geo::{Coord, LineString};

use crate::lines::{End, apart, tip, too_short};

/// How far from parallel two stretches may run and still be one line drawn twice: the sine
/// of the angle between them, 30 degrees. The two carriageways of a road follow the same
/// line to within a few degrees once each is simplified, and a road that crosses another,
/// or leaves it at a junction, does so more steeply than this.
const PARALLEL: f64 = 0.5;

/// The sharpest turn a line is followed through where three or more lines meet, as the
/// cosine of the angle it turns by, 60 degrees. Through a fork or a confluence a road or a
/// river carries on along the branch that turns least, and the branches of one bend no more
/// than this; at a crossing or a T, the line that would turn more stops.
const STRAIGHT_ENOUGH: f64 = 0.5;

/// What is left of each line once the stretches that run beside an earlier line are taken
/// out: for each line, in order, the pieces of it that are still to be drawn.
///
/// A stretch runs beside a line where it lies within `near` of it and heads the same way or
/// the opposite way, to within 30 degrees. The two carriageways of a road are such a pair at
/// every scale at which they are less than `near` apart, and so are the arms of a river that
/// parts round an island. Drawn both, they are one line drawn twice; so the first is drawn
/// whole, and the second only where it leaves the first. Which comes first is the caller's
/// to say, by the order of the lines: the longer of two carriageways, say, so that it is the
/// pieces of the shorter that are left.
///
/// A line that crosses another, or meets it at an angle, keeps its stretch near the other:
/// only lines that run side by side are one line. A line is not beside itself, so a road
/// that doubles back on itself in a hairpin keeps both legs.
///
/// Whether a stretch is beside another is decided at points no further apart than `near`,
/// so a piece starts or stops within `near` of where its line leaves the other. What is
/// dropped therefore leaves no hole wider than `near` + `near` / 2 between what is kept.
/// Nothing is taken out when `near` is zero or less. What has fewer than two positions is
/// not a line, and nothing of it is left.
#[must_use]
pub fn collapse_parallel(lines: &[LineString<f64>], near: f64) -> Vec<Vec<LineString<f64>>> {
    if near.is_nan() || near <= 0.0 {
        return lines
            .iter()
            .map(|line| {
                if line.0.len() < 2 {
                    Vec::new()
                } else {
                    vec![line.clone()]
                }
            })
            .collect();
    }
    let mut drawn = Drawn::new(near);
    lines
        .iter()
        .map(|line| {
            let pieces = drawn.beyond(line);
            for piece in &pieces {
                drawn.add(piece);
            }
            pieces
        })
        .collect()
}

/// How the lines a stroke runs through run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Either way, as roads do: a stroke enters a line by either end, and through a junction
    /// carries on along the line that turns least.
    Either,
    /// One way, the way each line runs, as rivers do: a stroke runs from the finish of a line
    /// into the start of the next, and through a confluence along the longest way upstream.
    Downstream,
}

/// The lines joined into strokes: each line followed through the places where it meets
/// others, along the one that continues it. Each stroke comes with the lines it is made of,
/// by their position in `lines`, in the order it runs through them.
///
/// Two ends meet when they are within `near` of one another; a stroke steps across the gap
/// between them. Which of the lines meeting at a place continue one another depends on how
/// they run:
///
/// - [`Flow::Either`]: where only two ends meet, the two lines are one, whatever the angle
///   between them. Where more meet -- a fork, an interchange -- the two that continue one
///   another most nearly straight are joined, then the next two, for as long as a pair turns
///   by no more than 60 degrees; a line that would turn more stops there. So a motorway is
///   one stroke through every interchange it runs straight through.
/// - [`Flow::Downstream`]: only the finish of a line and the start of another are joined,
///   so a stroke never runs up one branch and down another. Where two lines flow into one,
///   the one joined to it is the one with the longest way upstream, counted along the
///   lines that flow into each: a river is the longest way water takes to its mouth, as a
///   geographer reckons a main stem, and a tributary stops where it joins it. That is not
///   always the straightest: the Drava meets the Danube at as sharp an angle as the Danube
///   itself turns there.
///
/// This is a guess, as [`merge_lines`](crate::merge_lines) refuses to make: the geometry
/// cannot say which branch of a fork is the road. At a scale where a road is a hair across a
/// country, the straightest is the answer a reader's eye gives, and the pieces it would
/// otherwise be drawn in say more that is false.
///
/// How a line leaves an end is read from the first position at least `near` along it, so
/// that the stretch a simplification left at an end, or a step across a gap, does not turn
/// it. A line is not joined to itself: a ring stays open where it was cut.
///
/// What has fewer than two positions is not a line, and is in no stroke. A `near` of zero or
/// less joins only ends that coincide. The strokes come out in the order of the first line
/// of each, and each keeps the direction of that line.
#[must_use]
pub fn strokes(
    lines: &[LineString<f64>],
    near: f64,
    flow: Flow,
) -> Vec<(LineString<f64>, Vec<usize>)> {
    let near = if near.is_nan() { 0.0 } else { near.max(0.0) };
    // Every end of every line, and how the line leaves it.
    let ends: Vec<Tip> = (0..lines.len())
        .filter(|index| lines[*index].0.len() >= 2)
        .flat_map(|index| {
            [End::Start, End::Finish].map(|end| Tip {
                line: index,
                end,
                at: tip(&lines[index], end),
                heading: heading(&lines[index], end, near),
            })
        })
        .collect();
    let partner = partners(lines, &ends, near, flow);
    walk(lines, &ends, &partner)
}

/// For each end, the end it is joined to, if any: the pairs of ends that meet, ranked as
/// [`strokes`] says, taken best first while both are free.
fn partners(lines: &[LineString<f64>], ends: &[Tip], near: f64, flow: Flow) -> Vec<Option<usize>> {
    // The pairs of ends that meet, and that may be joined.
    let mut grid = Grid::new(near);
    for (position, end) in ends.iter().enumerate() {
        grid.add(end.at, position);
    }
    let mut pairs: Vec<Pair> = Vec::new();
    let mut meeting = vec![0usize; ends.len()];
    for (one, end) in ends.iter().enumerate() {
        for other in grid.around(end.at) {
            let them = &ends[other];
            if other <= one || them.line == end.line || apart(end.at, them.at) > near {
                continue;
            }
            meeting[one] += 1;
            meeting[other] += 1;
            // Two ends continue one another when the lines leave them in opposite directions.
            let straightness = -(end.heading.x * them.heading.x + end.heading.y * them.heading.y);
            let pair = match (flow, end.end, them.end) {
                (Flow::Either, _, _) | (Flow::Downstream, End::Finish, End::Start) => (one, other),
                (Flow::Downstream, End::Start, End::Finish) => (other, one),
                (Flow::Downstream, _, _) => continue,
            };
            pairs.push(Pair {
                upstream: 0.0,
                straightness,
                ends: pair,
            });
        }
    }

    // Each end is joined at most once: along the way upstream that is longest, where lines
    // run one way, and then to the straightest end still free.
    if flow == Flow::Downstream {
        let upstream = upstream(lines, &pairs, ends);
        for pair in &mut pairs {
            pair.upstream = upstream[ends[pair.ends.0].line];
        }
    }
    pairs.sort_by(|a, b| {
        b.upstream
            .total_cmp(&a.upstream)
            .then(b.straightness.total_cmp(&a.straightness))
            .then(a.ends.cmp(&b.ends))
    });
    let mut partner: Vec<Option<usize>> = vec![None; ends.len()];
    for Pair {
        straightness,
        ends: (one, other),
        ..
    } in pairs
    {
        let alone = meeting[one] == 1 && meeting[other] == 1;
        let joins = match flow {
            Flow::Either => alone || straightness >= STRAIGHT_ENOUGH,
            Flow::Downstream => true,
        };
        if partner[one].is_none() && partner[other].is_none() && joins {
            partner[one] = Some(other);
            partner[other] = Some(one);
        }
    }
    partner
}

/// The strokes the joined ends make: each line walked from the end of its stroke that comes
/// first, through the ends joined to one another.
fn walk(
    lines: &[LineString<f64>],
    ends: &[Tip],
    partner: &[Option<usize>],
) -> Vec<(LineString<f64>, Vec<usize>)> {
    let valid = |index: usize| lines[index].0.len() >= 2;
    // Each line's ends among `ends`, in the order Start, Finish.
    let mut of_line = vec![[usize::MAX; 2]; lines.len()];
    for (position, end) in ends.iter().enumerate() {
        of_line[end.line][usize::from(end.end == End::Finish)] = position;
    }
    let other_end = |position: usize| {
        let end = &ends[position];
        of_line[end.line][usize::from(end.end.opposite() == End::Finish)]
    };

    let mut used = vec![false; lines.len()];
    let mut joined = Vec::new();
    for first in (0..lines.len()).filter(|index| valid(*index)) {
        if used[first] {
            continue;
        }
        // Back from the first line's start to where its stroke begins, unless the stroke
        // comes round to the first line again, and is a loop that begins there.
        let start = of_line[first][0];
        let mut entry = start;
        while let Some(previous) = partner[entry] {
            if ends[previous].line == first {
                entry = start;
                break;
            }
            entry = other_end(previous);
        }
        let mut coords: Vec<Coord<f64>> = Vec::new();
        let mut members = Vec::new();
        loop {
            let line = ends[entry].line;
            used[line] = true;
            members.push(line);
            let mut walked = lines[line].0.clone();
            if ends[entry].end == End::Finish {
                walked.reverse();
            }
            // The step across the gap between two ends is the segment between them; where
            // they coincide there is no step, and the position is not repeated.
            let skip = usize::from(coords.last() == walked.first());
            coords.extend(walked.into_iter().skip(skip));
            let exit = other_end(entry);
            match partner[exit] {
                Some(next) if !used[ends[next].line] => entry = next,
                Some(next) if ends[next].line == members[0] => {
                    // Round to the start: the loop is closed across the last gap.
                    if coords.last() != coords.first() {
                        coords.push(coords[0]);
                    }
                    break;
                }
                _ => break,
            }
        }
        joined.push((LineString::new(coords), members));
    }
    joined
}

/// Which of the lines lie on a stroke too short to keep: `true` for each line to drop, in
/// the order of the lines.
///
/// The lines are joined into [`strokes`] across `near`, running as `flow` says, and each
/// stroke is judged as
/// [`too_short`] judges a line: kept when it is at least `shortest` long, or while it joins
/// two other strokes that are kept. A line goes with its stroke.
///
/// This is how a level tells a road worth drawing from one that is not, when what it holds
/// are lines of several classes. A road changes class along its way -- a motorway round each
/// town, a trunk road between them -- and each stretch is a line of its own, however long
/// the road; judged one by one, every stretch of a long road could be too short to keep,
/// and the road would go. Judged as the stroke they make together, the stretches stand or
/// fall as the road. Which stroke a line is on follows the straightest way through each
/// junction, as [`strokes`] does, so the length is the road's and not that of the network
/// it belongs to.
///
/// What has fewer than two positions is not a line, and goes.
#[must_use]
pub fn short_strokes(lines: &[LineString<f64>], shortest: f64, near: f64, flow: Flow) -> Vec<bool> {
    let joined = strokes(lines, near, flow);
    let drawn: Vec<LineString<f64>> = joined.iter().map(|(line, _)| line.clone()).collect();
    let mut dropped = vec![true; lines.len()];
    for ((_, members), short) in joined.iter().zip(too_short(&drawn, shortest, near)) {
        for member in members {
            dropped[*member] = short;
        }
    }
    dropped
}

/// Two ends that may be joined, and what ranks them: the longest way upstream of the line the
/// first is the finish of, where lines run one way, then how straight the two continue.
struct Pair {
    upstream: f64,
    straightness: f64,
    ends: (usize, usize),
}

/// For each line, the length of the longest way upstream of its finish: its own length, and
/// the longest way upstream of the lines whose finish meets its start. A loop, which water
/// does not make but data can, is counted round once.
fn upstream(lines: &[LineString<f64>], pairs: &[Pair], ends: &[Tip]) -> Vec<f64> {
    let mut inflow: Vec<Vec<usize>> = vec![Vec::new(); lines.len()];
    for pair in pairs {
        inflow[ends[pair.ends.1].line].push(ends[pair.ends.0].line);
    }
    // Depth first, without recursion: a river system is as deep as it is long.
    let mut length = vec![0.0; lines.len()];
    let mut state = vec![Visit::New; lines.len()];
    for root in 0..lines.len() {
        let mut stack = vec![(root, false)];
        while let Some((line, expanded)) = stack.pop() {
            if expanded {
                let longest = inflow[line]
                    .iter()
                    .filter(|from| state[**from] == Visit::Done)
                    .map(|from| length[*from])
                    .fold(0.0, f64::max);
                length[line] = Euclidean.length(&lines[line]) + longest;
                state[line] = Visit::Done;
            } else if state[line] == Visit::New {
                state[line] = Visit::Open;
                stack.push((line, true));
                stack.extend(
                    inflow[line]
                        .iter()
                        .filter(|from| state[**from] == Visit::New)
                        .map(|from| (*from, false)),
                );
            }
        }
    }
    length
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Visit {
    New,
    Open,
    Done,
}

/// An end of a line, where it is, and the direction the line leaves it in.
struct Tip {
    line: usize,
    end: End,
    at: Coord<f64>,
    heading: Coord<f64>,
}

/// The direction a line leaves one of its ends in, as a unit vector: towards the first
/// position at least `near` along it, or its other end when none is that far. Zero for a
/// line whose positions all coincide, which then continues every other equally.
fn heading(line: &LineString<f64>, end: End, near: f64) -> Coord<f64> {
    let at = tip(line, end);
    let far = |position: &&Coord<f64>| {
        let reach = apart(at, **position);
        reach > 0.0 && reach >= near
    };
    let towards = match end {
        End::Start => line.0.iter().find(far).or(line.0.last()),
        End::Finish => line.0.iter().rev().find(far).or(line.0.first()),
    }
    .copied()
    .unwrap_or(at);
    let length = apart(at, towards);
    if length > 0.0 {
        Coord {
            x: (towards.x - at.x) / length,
            y: (towards.y - at.y) / length,
        }
    } else {
        Coord { x: 0.0, y: 0.0 }
    }
}

/// The segments drawn so far, found by position.
struct Drawn {
    near: f64,
    segments: Vec<(Coord<f64>, Coord<f64>)>,
    /// The segments passing through each cell of a grid `2 * near` wide. A position within
    /// `near` of a segment lies in a cell beside one the segment is filed under: the segment
    /// is filed at points no more than `near` apart, the nearest of which to that position
    /// is at most `near` + `near` / 2 from it, less than a cell.
    grid: Grid,
}

impl Drawn {
    fn new(near: f64) -> Self {
        Self {
            near,
            segments: Vec::new(),
            grid: Grid::new(2.0 * near),
        }
    }

    fn add(&mut self, line: &LineString<f64>) {
        for pair in line.0.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let index = self.segments.len();
            self.segments.push((a, b));
            let mut last = None;
            for at in points_along(a, b, self.near) {
                let cell = self.grid.cell(at);
                if last != Some(cell) {
                    self.grid.file(cell, index);
                    last = Some(cell);
                }
            }
        }
    }

    /// Whether a position on a stretch heading `direction` lies beside a segment drawn.
    fn beside(&self, at: Coord<f64>, direction: Coord<f64>) -> bool {
        self.grid.around(at).any(|index| {
            let (a, b) = self.segments[index];
            let length = apart(a, b);
            if length == 0.0 || distance_to_segment(at, a, b) > self.near {
                return false;
            }
            let cross = (direction.x * (b.y - a.y) - direction.y * (b.x - a.x)) / length;
            cross.abs() <= PARALLEL
        })
    }

    /// The pieces of a line that do not run beside a segment drawn.
    fn beyond(&self, line: &LineString<f64>) -> Vec<LineString<f64>> {
        let mut pieces = Vec::new();
        if line.0.len() < 2 {
            return pieces;
        }
        let mut piece: Vec<Coord<f64>> = Vec::new();
        let finish = |piece: &mut Vec<Coord<f64>>, pieces: &mut Vec<LineString<f64>>| {
            if piece.len() >= 2 {
                pieces.push(LineString::new(std::mem::take(piece)));
            }
            piece.clear();
        };
        for pair in line.0.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let length = apart(a, b);
            if length == 0.0 {
                continue;
            }
            let direction = Coord {
                x: (b.x - a.x) / length,
                y: (b.y - a.y) / length,
            };
            // The segment is judged a step at a time, each step by its middle.
            let steps = steps(length, self.near);
            for step in 0..steps {
                let from = along(a, b, ratio(step, steps));
                let middle = along(
                    a,
                    b,
                    f64::midpoint(ratio(step, steps), ratio(step + 1, steps)),
                );
                if self.beside(middle, direction) {
                    if !piece.is_empty() && piece.last() != Some(&from) {
                        piece.push(from);
                    }
                    finish(&mut piece, &mut pieces);
                } else if piece.is_empty() {
                    piece.push(from);
                }
            }
            if !piece.is_empty() {
                piece.push(b);
            }
        }
        finish(&mut piece, &mut pieces);
        pieces
    }
}

/// How many steps no longer than `near` a segment `length` long is cut into.
fn steps(length: f64, near: f64) -> usize {
    // A count of steps along one segment of a map, far inside a usize.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a positive count of steps, far inside a usize"
    )]
    let count = (length / near).ceil() as usize;
    count.max(1)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counts of steps along one segment, far inside an f64's integers"
)]
fn ratio(step: usize, steps: usize) -> f64 {
    step as f64 / steps as f64
}

/// The positions along a segment no more than `near` apart, both ends included.
fn points_along(a: Coord<f64>, b: Coord<f64>, near: f64) -> impl Iterator<Item = Coord<f64>> {
    let steps = steps(apart(a, b), near);
    (0..=steps).map(move |step| along(a, b, ratio(step, steps)))
}

fn along(a: Coord<f64>, b: Coord<f64>, ratio: f64) -> Coord<f64> {
    Coord {
        x: a.x + (b.x - a.x) * ratio,
        y: a.y + (b.y - a.y) * ratio,
    }
}

fn distance_to_segment(at: Coord<f64>, a: Coord<f64>, b: Coord<f64>) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let squared = dx * dx + dy * dy;
    let ratio = if squared == 0.0 {
        0.0
    } else {
        (((at.x - a.x) * dx + (at.y - a.y) * dy) / squared).clamp(0.0, 1.0)
    };
    apart(at, along(a, b, ratio))
}

/// Things filed by position in a grid of square cells, found again by the cells around a
/// position.
struct Grid {
    /// The width of a cell; any width at all when nothing is near anything but itself.
    width: f64,
    cells: HashMap<(i64, i64), Vec<usize>>,
}

impl Grid {
    fn new(width: f64) -> Self {
        Self {
            width: if width > 0.0 { width } else { 1.0 },
            cells: HashMap::new(),
        }
    }

    fn cell(&self, at: Coord<f64>) -> (i64, i64) {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a number of cells, far inside an i64"
        )]
        let count = |value: f64| (value / self.width).floor() as i64;
        (count(at.x), count(at.y))
    }

    fn add(&mut self, at: Coord<f64>, item: usize) {
        self.file(self.cell(at), item);
    }

    fn file(&mut self, cell: (i64, i64), item: usize) {
        self.cells.entry(cell).or_default().push(item);
    }

    /// What is filed in the cell of a position and in the eight around it.
    fn around(&self, at: Coord<f64>) -> impl Iterator<Item = usize> + '_ {
        let (column, row) = self.cell(at);
        (-1..=1)
            .flat_map(move |across| (-1..=1).map(move |down| (column + across, row + down)))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use geo::line_string;

    use super::*;

    fn along_x(from: f64, to: f64, y: f64) -> LineString<f64> {
        line_string![(x: from, y: y), (x: to, y: y)]
    }

    fn spans(pieces: &[LineString<f64>]) -> Vec<(f64, f64)> {
        pieces
            .iter()
            .map(|piece| (piece.0[0].x, piece.0[piece.0.len() - 1].x))
            .collect()
    }

    #[test]
    fn the_second_of_two_carriageways_is_not_drawn() {
        // Two carriageways half a unit apart, running opposite ways.
        let lines = [along_x(0.0, 100.0, 0.0), along_x(100.0, 0.0, 0.5)];
        let left = collapse_parallel(&lines, 1.0);
        assert_eq!(spans(&left[0]), [(0.0, 100.0)]);
        assert!(left[1].is_empty(), "{:?}", left[1]);
    }

    #[test]
    fn a_line_is_drawn_where_it_leaves_the_one_beside_it() {
        // The second runs beside the first from 0 to 50, then carries on alone to 80.
        let lines = [along_x(0.0, 50.0, 0.0), along_x(0.0, 80.0, 0.5)];
        let left = collapse_parallel(&lines, 1.0);
        assert_eq!(left[1].len(), 1);
        let (start, end) = spans(&left[1])[0];
        assert!((50.0..=51.0).contains(&start), "starts at {start}");
        assert!((end - 80.0).abs() < 1e-9);
    }

    #[test]
    fn lines_farther_apart_than_near_are_both_drawn() {
        let lines = [along_x(0.0, 100.0, 0.0), along_x(0.0, 100.0, 1.5)];
        let left = collapse_parallel(&lines, 1.0);
        assert_eq!(spans(&left[1]), [(0.0, 100.0)]);
    }

    #[test]
    fn a_line_that_crosses_another_is_drawn_whole() {
        let lines = [
            along_x(0.0, 100.0, 0.0),
            line_string![(x: 50.0, y: -50.0), (x: 50.0, y: 50.0)],
            // And one that leaves it at 45 degrees.
            line_string![(x: 20.0, y: 0.0), (x: 60.0, y: 40.0)],
        ];
        let left = collapse_parallel(&lines, 1.0);
        assert_eq!(left[1], [lines[1].clone()]);
        assert_eq!(left[2], [lines[2].clone()]);
    }

    #[test]
    fn a_hairpin_keeps_both_legs() {
        let hairpin = [line_string![(x: 0.0, y: 0.0), (x: 100.0, y: 0.0), (x: 0.0, y: 0.5)]];
        assert_eq!(collapse_parallel(&hairpin, 1.0)[0], hairpin);
    }

    #[test]
    fn nothing_is_beside_anything_without_a_reach() {
        let lines = [along_x(0.0, 100.0, 0.0), along_x(0.0, 100.0, 0.0)];
        assert_eq!(collapse_parallel(&lines, 0.0)[1], [lines[1].clone()]);
        assert!(collapse_parallel(&[line_string![(x: 0.0, y: 0.0)]], 1.0)[0].is_empty());
    }

    #[test]
    fn a_line_beside_one_dropped_is_drawn() {
        // The third is beside the second only, which is beside the first and not drawn: the
        // third is compared with what is drawn, so it stays.
        let lines = [
            along_x(0.0, 100.0, 0.0),
            along_x(0.0, 100.0, 0.8),
            along_x(0.0, 100.0, 1.6),
        ];
        let left = collapse_parallel(&lines, 1.0);
        assert!(left[1].is_empty());
        assert_eq!(spans(&left[2]), [(0.0, 100.0)]);
    }

    fn members(joined: &[(LineString<f64>, Vec<usize>)]) -> Vec<Vec<usize>> {
        joined.iter().map(|(_, members)| members.clone()).collect()
    }

    #[test]
    fn a_road_is_followed_straight_through_a_fork() {
        // A road from the west forks at the origin: one branch carries on east, bending
        // twenty degrees, the other turns north-east, bending fifty.
        let lines = [
            along_x(-100.0, 0.0, 0.0),
            line_string![(x: 0.0, y: 0.0), (x: 94.0, y: 34.0)],
            line_string![(x: 0.0, y: 0.0), (x: 64.0, y: 77.0)],
        ];
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Either)),
            [vec![0, 1], vec![2]]
        );
    }

    #[test]
    fn a_crossing_is_two_strokes() {
        let lines = [
            along_x(-100.0, 0.0, 0.0),
            line_string![(x: 0.0, y: 0.0), (x: 0.0, y: 100.0)],
            along_x(0.0, 100.0, 0.0),
            line_string![(x: 0.0, y: -100.0), (x: 0.0, y: 0.0)],
        ];
        // The second stroke keeps the direction of its first line, northwards, so it runs
        // through the line from the south first.
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Either)),
            [vec![0, 2], vec![3, 1]]
        );
    }

    #[test]
    fn a_line_that_would_turn_too_sharply_stops() {
        // A T: the stem meets the bar at right angles, and the bar is one line through it.
        let lines = [
            along_x(-100.0, 0.0, 0.0),
            along_x(0.0, 100.0, 0.0),
            line_string![(x: 0.0, y: 0.0), (x: 0.0, y: 100.0)],
        ];
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Either)),
            [vec![0, 1], vec![2]]
        );
        // Two lines meeting alone are one, however sharply.
        let corner = [lines[0].clone(), lines[2].clone()];
        assert_eq!(members(&strokes(&corner, 1.0, Flow::Either)), [vec![0, 1]]);
    }

    #[test]
    fn a_stroke_steps_across_a_gap_no_wider_than_near() {
        let lines = [along_x(0.0, 10.0, 0.0), along_x(10.5, 20.0, 0.0)];
        let joined = strokes(&lines, 1.0, Flow::Either);
        assert_eq!(members(&joined), [vec![0, 1]]);
        assert_eq!(
            joined[0].0,
            line_string![
                (x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.5, y: 0.0), (x: 20.0, y: 0.0)
            ]
        );
        assert_eq!(
            members(&strokes(&lines, 0.4, Flow::Either)),
            [vec![0], vec![1]]
        );
    }

    #[test]
    fn a_stroke_keeps_the_direction_of_its_first_line() {
        // The first line runs west, and is entered from its own start.
        let lines = [
            along_x(10.0, 0.0, 0.0),
            along_x(20.0, 10.0, 0.0),
            along_x(-10.0, 0.0, 0.0),
        ];
        let joined = strokes(&lines, 1.0, Flow::Either);
        assert_eq!(members(&joined), [vec![1, 0, 2]]);
        let coords = &joined[0].0.0;
        assert_eq!((coords[0].x, coords[coords.len() - 1].x), (20.0, -10.0));
    }

    #[test]
    fn a_loop_comes_back_closed() {
        let lines = [
            line_string![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0)],
            line_string![(x: 10.0, y: 10.0), (x: 0.0, y: 10.0), (x: 0.0, y: 0.5)],
        ];
        let joined = strokes(&lines, 1.0, Flow::Either);
        assert_eq!(members(&joined), [vec![0, 1]]);
        let coords = &joined[0].0.0;
        assert_eq!(coords.first(), coords.last());
    }

    #[test]
    fn a_road_of_short_stretches_is_kept_whole() {
        // A road of four stretches, each shorter than the shortest kept, of two classes the
        // caller never let join; and a spur as short, ending in the air.
        let road = [
            along_x(0.0, 4.0, 0.0),
            along_x(4.0, 8.0, 0.0),
            along_x(8.0, 12.0, 0.0),
            along_x(12.0, 16.0, 0.0),
            line_string![(x: 8.0, y: 0.0), (x: 8.0, y: 4.0)],
        ];
        assert_eq!(
            short_strokes(&road, 10.0, 1.0, Flow::Either),
            [false, false, false, false, true]
        );
        assert_eq!(
            too_short(&road, 10.0, 1.0)[..2],
            [true, true],
            "one by one, they go"
        );
        assert_eq!(
            short_strokes(&road[..2], 10.0, 1.0, Flow::Either),
            [true, true]
        );
    }

    #[test]
    fn a_river_runs_on_along_the_longest_way_upstream() {
        // A river from the north-west, 300 long, and a tributary from the north, 100 long,
        // meet at the origin and flow on south: the tributary runs straight on, the river
        // turns by 45 degrees.
        let lines = [
            line_string![(x: -212.0, y: 212.0), (x: 0.0, y: 0.0)],
            line_string![(x: 0.0, y: 100.0), (x: 0.0, y: 0.0)],
            line_string![(x: 0.0, y: 0.0), (x: 0.0, y: -100.0)],
        ];
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Either)),
            [vec![0], vec![1, 2]]
        );
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Downstream)),
            [vec![0, 2], vec![1]]
        );
    }

    #[test]
    fn a_river_never_runs_up_another() {
        // Two rivers from either side meet head on and flow off south: the straightest pair
        // is the two that flow in.
        let lines = [
            along_x(-100.0, 0.0, 0.0),
            along_x(100.0, 0.0, 0.0),
            line_string![(x: 0.0, y: 0.0), (x: 0.0, y: -100.0)],
        ];
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Either)),
            [vec![0, 1], vec![2]]
        );
        // Downstream, the one that flows off is joined to one of the two, either.
        let downstream = members(&strokes(&lines, 1.0, Flow::Downstream));
        assert_eq!(downstream.len(), 2, "{downstream:?}");
        assert!(!downstream.contains(&vec![2]), "{downstream:?}");
        // Nor two that part: the start of one is never joined to the start of another.
        let parting = [
            line_string![(x: 0.0, y: 0.0), (x: -100.0, y: 0.0)],
            line_string![(x: 0.0, y: 0.0), (x: 100.0, y: 0.0)],
        ];
        assert_eq!(
            members(&strokes(&parting, 1.0, Flow::Downstream)),
            [vec![0], vec![1]]
        );
    }

    #[test]
    fn a_loop_in_a_river_is_counted_once() {
        let lines = [
            line_string![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0)],
            line_string![(x: 10.0, y: 0.0), (x: 10.0, y: 10.0), (x: 0.0, y: 0.0)],
        ];
        assert_eq!(
            members(&strokes(&lines, 1.0, Flow::Downstream)),
            [vec![0, 1]]
        );
    }

    #[test]
    fn what_is_not_a_line_is_in_no_stroke() {
        let lines = [line_string![(x: 0.0, y: 0.0)], along_x(0.0, 10.0, 0.0)];
        assert_eq!(members(&strokes(&lines, 1.0, Flow::Either)), [vec![1]]);
    }
}
