//! Lines that meet at their ends: joining the ones that continue one another, and telling the
//! short ones that hold others together from the ones too short to keep.

use std::collections::HashMap;

use geo::line_measures::{Euclidean, Length};
use geo::{Coord, LineString};

/// The lines, with every pair that continues one another joined into one.
///
/// Two lines continue one another where an end of one lies exactly on an end of the other
/// and no third line ends there. A place where three or more ends meet is a junction, and a
/// line that stops at a junction stops there: which two of its branches continue one
/// another is not something the geometry can say, and guessing would join a main road to a
/// side street. A line whose end meets nothing stops too. Lines that only cross, or touch
/// another line between its ends, are not joined.
///
/// Ends are compared exactly, bit for bit. The lines this is meant for come out of a store
/// that holds coordinates on a fixed grid, so two ends on the same node are the same
/// numbers, and a tolerance would only join ends that are merely close.
///
/// A chain of lines that closes on itself comes back as one closed line. A line with fewer
/// than two positions is not a line, and is dropped.
///
/// The result is deterministic: joined lines come out in the order of the first line of
/// each, and each keeps the direction of that line. Each comes with the lines it was joined
/// from, as their positions in `lines`.
#[must_use]
pub fn merge_lines(lines: &[LineString<f64>]) -> Vec<(LineString<f64>, Vec<usize>)> {
    let is_line = |line: &LineString<f64>| line.0.len() >= 2;

    let mut nodes: HashMap<Key, Vec<LineEnd>> = HashMap::new();
    for (index, line) in lines.iter().enumerate().filter(|(_, line)| is_line(line)) {
        for end in [End::Start, End::Finish] {
            nodes
                .entry(key(tip(line, end)))
                .or_default()
                .push(LineEnd { index, end });
        }
    }

    let mut used = vec![false; lines.len()];
    let mut merged = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if used[index] || !is_line(line) {
            continue;
        }
        used[index] = true;
        let mut chain = Chain {
            coords: line.0.clone(),
            members: vec![index],
            head: LineEnd {
                index,
                end: End::Start,
            },
            tail: LineEnd {
                index,
                end: End::Finish,
            },
        };
        chain.grow(lines, &nodes, &mut used, Side::Tail);
        chain.grow(lines, &nodes, &mut used, Side::Head);
        merged.push((LineString::new(chain.coords), chain.members));
    }
    merged
}

/// Which of the lines are too short to keep, where a line shorter than `shortest` is too
/// short to draw: `true` for each line to drop, in the order of the lines.
///
/// A line at least `shortest` long is kept. A shorter one is kept only while it joins two
/// others: while its ends are more than `near` apart, and each lies within `near` of an end
/// of a line that is kept -- two different lines, one at each end.
///
/// Length alone would be the wrong measure, because a road is not one line. It stops at
/// every junction and wherever what it is changes, and at a small scale the stretch between
/// two roundabouts, or the two carriageways a road parts into past a town, is shorter than
/// anything worth drawing; dropped for that, it leaves the road in pieces. A short line
/// that ends in the air, or stands alone, or beside one other like it, holds nothing
/// together and goes. When it goes, a short line it was holding may join nothing any more,
/// and goes in turn.
///
/// `near` is how far apart two ends may be and still be one place at the scale the lines
/// are drawn at. A line whose own ends are that close is the place itself -- the arc of a
/// roundabout, the slip between two carriageways -- and goes: the lines it joined still end
/// within `near` of one another, and hold one another without it. So nothing dropped leaves
/// a hole wider than `near` between two lines that are kept. Only ends hold: a short line
/// that stops against the middle of another is not held there.
///
/// What has fewer than two positions is not a line, and goes. Nothing else does when
/// `shortest` is zero or less. A `near` of zero or less holds only ends that coincide.
///
/// The answer does not depend on the order of the lines.
#[must_use]
pub fn too_short(lines: &[LineString<f64>], shortest: f64, near: f64) -> Vec<bool> {
    let near = near.max(0.0);
    let tips = |index: usize| [End::Start, End::Finish].map(|end| tip(&lines[index], end));

    // The short lines long enough to join two places are the only ones whose fate depends
    // on other lines. They are kept until found to join nothing.
    let mut dropped = vec![false; lines.len()];
    let mut joiners = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if line.0.len() < 2 {
            dropped[index] = true;
        } else if Euclidean.length(line) < shortest {
            let [start, finish] = tips(index);
            if apart(start, finish) > near {
                joiners.push(index);
            } else {
                dropped[index] = true;
            }
        }
    }

    // The lines ending near each end of each of them.
    let mut ends = Ends::around(joiners.iter().flat_map(|index| tips(*index)), near);
    for index in (0..lines.len()).filter(|index| !dropped[*index]) {
        for tip in tips(index) {
            ends.add(tip, index);
        }
    }
    let holders: Vec<[Vec<usize>; 2]> = joiners
        .iter()
        .map(|&index| tips(index).map(|tip| ends.near(tip, index)))
        .collect();

    // Dropping one can only matter to the short lines it was holding, so those are looked
    // at again, and nothing else is.
    let positions: HashMap<usize, usize> = joiners
        .iter()
        .enumerate()
        .map(|(position, index)| (*index, position))
        .collect();
    let mut held: Vec<Vec<usize>> = vec![Vec::new(); joiners.len()];
    for (position, holders) in holders.iter().enumerate() {
        for holder in holders.iter().flatten() {
            if let Some(holder) = positions.get(holder) {
                held[*holder].push(position);
            }
        }
    }
    let mut pending: Vec<usize> = (0..joiners.len()).collect();
    while let Some(position) = pending.pop() {
        if dropped[joiners[position]] || joins(&holders[position], &dropped) {
            continue;
        }
        dropped[joiners[position]] = true;
        pending.extend(
            held[position]
                .iter()
                .filter(|other| !dropped[joiners[**other]]),
        );
    }
    dropped
}

/// Whether a line is held at both ends by two different lines that are kept, given the lines
/// ending near each of its ends.
fn joins(holders: &[Vec<usize>; 2], dropped: &[bool]) -> bool {
    let kept = |line: &&usize| !dropped[**line];
    let [start, finish] = holders;
    start
        .iter()
        .filter(kept)
        .any(|one| finish.iter().filter(kept).any(|other| other != one))
}

pub(crate) fn apart(a: Coord<f64>, b: Coord<f64>) -> f64 {
    (a.x - b.x).hypot(a.y - b.y)
}

/// The line ends lying around some places, found by place.
///
/// A grid of cells `near` wide, holding only the cells around the places it was made for:
/// the ends near one of them are then in its cell or one of the eight around it, and an
/// end far from all of them is not held at all.
struct Ends {
    near: f64,
    /// The width of a cell: `near`, or any width at all when only ends that coincide are
    /// near one another.
    width: f64,
    /// The ends in each cell, each with the line it is an end of.
    cells: HashMap<Cell, Vec<(Coord<f64>, usize)>>,
}

/// A cell of the grid, by its column and row.
type Cell = (i64, i64);

impl Ends {
    fn around(places: impl Iterator<Item = Coord<f64>>, near: f64) -> Self {
        let mut ends = Self {
            near,
            width: if near > 0.0 { near } else { 1.0 },
            cells: HashMap::new(),
        };
        for place in places {
            for cell in neighbourhood(ends.cell(place)) {
                ends.cells.entry(cell).or_default();
            }
        }
        ends
    }

    /// The cell a position is in.
    fn cell(&self, place: Coord<f64>) -> Cell {
        // A cell is counted in whole widths from the origin, and no coordinate a map holds
        // is so many widths away that the count leaves an `i64`.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a number of cells, far inside an i64"
        )]
        let count = |value: f64| (value / self.width).floor() as i64;
        (count(place.x), count(place.y))
    }

    /// Counts an end of the line `index`, if it lies around one of the places.
    fn add(&mut self, tip: Coord<f64>, index: usize) {
        let cell = self.cell(tip);
        if let Some(cell) = self.cells.get_mut(&cell) {
            cell.push((tip, index));
        }
    }

    /// The lines other than `index` with an end within `near` of a place.
    fn near(&self, place: Coord<f64>, index: usize) -> Vec<usize> {
        neighbourhood(self.cell(place))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .filter(|(tip, other)| *other != index && apart(*tip, place) <= self.near)
            .map(|(_, other)| *other)
            .collect()
    }
}

/// A cell and the eight around it.
fn neighbourhood((column, row): Cell) -> impl Iterator<Item = Cell> {
    (-1..=1).flat_map(move |across| (-1..=1).map(move |down| (column + across, row + down)))
}

/// One of the two ends of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Start,
    Finish,
}

impl End {
    pub(crate) fn opposite(self) -> Self {
        match self {
            End::Start => End::Finish,
            End::Finish => End::Start,
        }
    }
}

/// An end of one of the input lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LineEnd {
    index: usize,
    end: End,
}

/// Which side of a chain is growing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Head,
    Tail,
}

/// A line being grown from the input lines, and the input line ends at each of its sides.
struct Chain {
    coords: Vec<Coord<f64>>,
    /// The lines it is made of.
    members: Vec<usize>,
    head: LineEnd,
    tail: LineEnd,
}

impl Chain {
    /// Attaches lines at one side for as long as that side ends on a node where exactly one
    /// other line end waits, and that line has not been taken.
    fn grow(
        &mut self,
        lines: &[LineString<f64>],
        nodes: &HashMap<Key, Vec<LineEnd>>,
        used: &mut [bool],
        side: Side,
    ) {
        loop {
            let (ours, tip) = match side {
                Side::Head => (self.head, self.coords[0]),
                Side::Tail => (self.tail, self.coords[self.coords.len() - 1]),
            };
            let Some([first, second]) = nodes.get(&key(tip)).map(Vec::as_slice) else {
                return;
            };
            let other = if *first == ours { *second } else { *first };
            // A chain that has come round to its own other side is a loop, and is done.
            if used[other.index] {
                return;
            }
            used[other.index] = true;
            self.members.push(other.index);

            // The attached line enters at `other.end`, so it is walked from there, and the
            // position it shares with the chain is not repeated.
            let mut attached = lines[other.index].0.clone();
            if other.end == End::Finish {
                attached.reverse();
            }
            let far = LineEnd {
                index: other.index,
                end: other.end.opposite(),
            };
            match side {
                Side::Tail => {
                    self.coords.extend(attached.into_iter().skip(1));
                    self.tail = far;
                }
                Side::Head => {
                    attached.reverse();
                    attached.pop();
                    attached.extend_from_slice(&self.coords);
                    self.coords = attached;
                    self.head = far;
                }
            }
        }
    }
}

pub(crate) fn tip(line: &LineString<f64>, end: End) -> Coord<f64> {
    match end {
        End::Start => line.0[0],
        End::Finish => line.0[line.0.len() - 1],
    }
}

/// The bits of a position, so that ends can be found by hashing.
type Key = (u64, u64);

fn key(coord: Coord<f64>) -> Key {
    // Zero and negative zero are the same position, and must be the same key.
    let normalised = |value: f64| if value == 0.0 { 0.0f64 } else { value };
    (normalised(coord.x).to_bits(), normalised(coord.y).to_bits())
}

#[cfg(test)]
mod tests {
    use geo::line_string;

    use super::*;

    /// The merged lines, without what each was joined from.
    fn joined(lines: &[LineString<f64>]) -> Vec<LineString<f64>> {
        merge_lines(lines)
            .into_iter()
            .map(|(line, _)| line)
            .collect()
    }

    #[test]
    fn a_joined_line_names_the_lines_it_was_joined_from() {
        let members: Vec<Vec<usize>> = merge_lines(&[
            along(1.0, 2.0),
            line_string![(x: 9.0, y: 9.0)],
            along(5.0, 6.0),
            along(3.0, 2.0),
            along(0.0, 1.0),
        ])
        .into_iter()
        .map(|(_, members)| members)
        .collect();
        assert_eq!(members, [vec![0, 3, 4], vec![2]]);
    }

    #[test]
    fn joins_lines_that_continue_one_another() {
        let merged = joined(&[
            line_string![(x: 1.0, y: 0.0), (x: 2.0, y: 0.0)],
            line_string![(x: 3.0, y: 0.0), (x: 2.0, y: 0.0)],
            line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0)],
        ]);
        assert_eq!(
            merged,
            [line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 2.0, y: 0.0), (x: 3.0, y: 0.0)]],
            "reversed where needed, in the direction of the first line"
        );
    }

    #[test]
    fn stops_at_a_junction() {
        let merged = joined(&[
            line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0)],
            line_string![(x: 1.0, y: 0.0), (x: 2.0, y: 0.0)],
            line_string![(x: 1.0, y: 0.0), (x: 1.0, y: 1.0)],
            line_string![(x: 2.0, y: 0.0), (x: 3.0, y: 0.0)],
        ]);
        assert_eq!(
            merged,
            [
                line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0)],
                line_string![(x: 1.0, y: 0.0), (x: 2.0, y: 0.0), (x: 3.0, y: 0.0)],
                line_string![(x: 1.0, y: 0.0), (x: 1.0, y: 1.0)],
            ]
        );
    }

    #[test]
    fn a_chain_that_closes_comes_back_closed() {
        let merged = joined(&[
            line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0)],
            line_string![(x: 1.0, y: 1.0), (x: 0.0, y: 1.0), (x: 0.0, y: 0.0)],
        ]);
        assert_eq!(merged.len(), 1);
        assert!(merged[0].is_closed());
        assert_eq!(merged[0].0.len(), 5);

        let ring =
            [line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0), (x: 0.0, y: 0.0)]];
        assert_eq!(joined(&ring), ring, "a loop on its own");
    }

    #[test]
    fn a_loop_meeting_a_line_stops_where_they_meet() {
        let ring =
            line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0), (x: 0.0, y: 0.0)];
        let tail = line_string![(x: 0.0, y: 0.0), (x: -1.0, y: 0.0)];
        assert_eq!(
            joined(&[ring.clone(), tail.clone()]),
            [ring, tail],
            "three ends meet at the origin"
        );
    }

    #[test]
    fn does_not_join_lines_that_only_cross() {
        let lines = vec![
            line_string![(x: -1.0, y: 0.0), (x: 1.0, y: 0.0)],
            line_string![(x: 0.0, y: -1.0), (x: 0.0, y: 1.0)],
        ];
        assert_eq!(joined(&lines), lines);
    }

    #[test]
    fn compares_ends_exactly_but_treats_negative_zero_as_zero() {
        let merged = joined(&[
            line_string![(x: -1.0, y: 0.0), (x: -0.0, y: 0.0)],
            line_string![(x: 0.0, y: -0.0), (x: 1.0, y: 0.0)],
            line_string![(x: 1.000_000_1, y: 0.0), (x: 2.0, y: 0.0)],
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].0.len(), 3);
    }

    #[test]
    fn drops_what_is_not_a_line() {
        assert!(joined(&[line_string![(x: 0.0, y: 0.0)]]).is_empty());
    }

    /// A line along the x axis from `from` to `to`.
    fn along(from: f64, to: f64) -> LineString<f64> {
        line_string![(x: from, y: 0.0), (x: to, y: 0.0)]
    }

    #[test]
    fn a_short_line_joining_two_others_is_kept() {
        let road = [along(0.0, 10.0), along(10.0, 13.0), along(13.0, 20.0)];
        assert_eq!(too_short(&road, 5.0, 1.0), [false, false, false]);
        // The same short line with nothing beyond it, and with nothing either side.
        assert_eq!(too_short(&road[..2], 5.0, 1.0), [false, true]);
        assert_eq!(too_short(&road[1..2], 5.0, 1.0), [true]);
    }

    #[test]
    fn a_run_of_short_lines_is_kept_or_dropped_whole() {
        let joining = [
            along(0.0, 10.0),
            along(10.0, 13.0),
            along(13.0, 16.0),
            along(16.0, 19.0),
            along(19.0, 30.0),
        ];
        assert_eq!(too_short(&joining, 5.0, 1.0), [false; 5]);
        assert_eq!(
            too_short(&joining[..4], 5.0, 1.0),
            [false, true, true, true],
            "the last ends in the air, then the one before it, then the first"
        );
    }

    #[test]
    fn a_line_no_longer_than_a_place_is_dropped_and_its_neighbours_still_meet() {
        // A road, the arc of a roundabout half a unit across, a short stretch, a second
        // arc, and the road again.
        let road = [
            along(0.0, 10.0),
            along(10.0, 10.5),
            along(10.5, 13.0),
            along(13.0, 13.5),
            along(13.5, 30.0),
        ];
        assert_eq!(
            too_short(&road, 5.0, 1.0),
            [false, true, false, true, false],
            "the stretch between the arcs is held across them"
        );
    }

    #[test]
    fn two_carriageways_between_two_roads_are_kept() {
        let lines = [
            along(0.0, 10.0),
            line_string![(x: 10.0, y: 0.0), (x: 11.0, y: 0.1), (x: 12.0, y: 0.1), (x: 13.0, y: 0.0)],
            line_string![(x: 10.0, y: 0.0), (x: 11.0, y: -0.1), (x: 12.0, y: -0.1), (x: 13.0, y: 0.0)],
            along(13.0, 30.0),
        ];
        assert_eq!(too_short(&lines, 5.0, 1.0), [false; 4]);
        assert_eq!(
            too_short(&lines[1..3], 5.0, 1.0),
            [true, true],
            "alone, each has only the other at both ends, and they join nothing"
        );
    }

    #[test]
    fn only_ends_hold_a_short_line() {
        // The short line stops against the middle of the long one, which has no end there.
        let lines = [
            line_string![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 20.0, y: 0.0)],
            line_string![(x: 10.0, y: 0.0), (x: 10.0, y: 3.0)],
            line_string![(x: 10.0, y: 3.0), (x: 10.0, y: 20.0)],
        ];
        assert_eq!(too_short(&lines, 5.0, 1.0), [false, true, false]);
    }

    #[test]
    fn ends_are_held_as_far_as_near_reaches_and_no_farther() {
        let gap = |width: f64| {
            [
                along(0.0, 10.0),
                along(10.0 + width, 13.0),
                along(13.0, 20.0),
            ]
        };
        assert_eq!(too_short(&gap(1.0), 5.0, 1.0), [false, false, false]);
        assert_eq!(too_short(&gap(1.5), 5.0, 1.0), [false, true, false]);
        assert_eq!(
            too_short(&gap(0.0), 5.0, 0.0),
            [false, false, false],
            "with no reach at all, ends that coincide still meet"
        );
        assert_eq!(too_short(&gap(0.001), 5.0, 0.0), [false, true, false]);
    }

    #[test]
    fn nothing_is_short_without_a_length_to_be_shorter_than() {
        let lines = [along(0.0, 0.001), line_string![(x: 0.0, y: 0.0)]];
        assert_eq!(
            too_short(&lines, 0.0, 1.0),
            [false, true],
            "what is not a line still goes"
        );
    }

    #[test]
    fn the_answer_is_the_same_whatever_the_order_of_the_lines() {
        let lines = [
            along(0.0, 10.0),
            along(10.0, 13.0),
            along(13.0, 16.0),
            line_string![(x: 13.0, y: 0.0), (x: 13.0, y: 3.0)],
            along(16.0, 30.0),
            along(30.0, 33.0),
            along(-200.0, -197.0),
        ];
        let forward = too_short(&lines, 5.0, 1.0);
        assert_eq!(forward, [false, false, false, true, false, true, true]);
        let mut reversed: Vec<LineString<f64>> = lines.to_vec();
        reversed.reverse();
        let mut backward = too_short(&reversed, 5.0, 1.0);
        backward.reverse();
        assert_eq!(forward, backward);
    }
}
