//! The fixed grid coordinates are stored on.

use arpentry_index::{Entry, Rect};
use geo::{Coord, MapCoords};

use crate::feature::Zooms;
use crate::mercator::WORLD;

/// The side of a cell of the grid coordinates are stored on, in metres: the width of the
/// world over 2^32, a little under a centimetre.
///
/// Stored coordinates are 32-bit integers across the width of the world. That is exact
/// where it matters -- two features that share a vertex share it bit for bit after they
/// are read back, and an envelope is an integer box that a query compares exactly -- and it
/// is half the size of a pair of `f64`, before the deltas between vertices shrink it again.
pub const GRID: f64 = WORLD / 4_294_967_296.0;

/// A geometry moved onto the grid it would be stored on: every coordinate rounded to its
/// cell, as [`CollectionWriter::add`](crate::CollectionWriter::add) rounds it.
///
/// Rounding moves vertices by up to half a centimetre, which is enough to make a ring cross
/// itself or its neighbour where two of them ran that close. A producer that has to store
/// valid polygons snaps first and makes them valid after, on the coordinates that will be
/// stored rather than the ones it computed.
#[must_use]
pub fn snap<G: MapCoords<f64, f64, Output = G>>(geometry: &G) -> G {
    geometry.map_coords(|coord| Coord {
        x: from_grid(to_grid(coord.x)),
        y: from_grid(to_grid(coord.y)),
    })
}

/// The cell a coordinate falls in. Past the edge of the world a coordinate is clamped to
/// it, and one that is not a number is taken as the origin.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped into the range of an i32 first; NaN becomes zero"
)]
pub(crate) fn to_grid(value: f64) -> i32 {
    (value / GRID)
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
}

/// The coordinate of a cell, in metres.
#[must_use]
pub(crate) fn from_grid(cell: i32) -> f64 {
    f64::from(cell) * GRID
}

/// The index entry that a query for an area and some zooms asks the tree to meet.
///
/// An envelope on the grid meets a real rectangle exactly when it meets the smallest grid
/// box holding every cell inside the rectangle, so the query rounds its lower corner up and
/// its upper corner down. A rectangle too thin to hold a cell gives a box with its corners
/// crossed, which meets nothing, as it should.
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped into the range of an i32 first"
)]
pub(crate) fn query(area: Rect, zooms: Zooms) -> Entry {
    let lower = |value: f64| {
        (value / GRID)
            .ceil()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    };
    let upper = |value: f64| {
        (value / GRID)
            .floor()
            .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32
    };
    Entry::new(
        [lower(area.min[0]), lower(area.min[1])],
        [upper(area.max[0]), upper(area.max[1])],
        zooms.min()..zooms.end(),
    )
}

/// The rectangle in metres of an index entry.
pub(crate) fn rect(entry: &Entry) -> Rect {
    Rect::new(
        [from_grid(entry.min[0]), from_grid(entry.min[1])],
        [from_grid(entry.max[0]), from_grid(entry.max[1])],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_coordinate_reads_back_on_the_grid() {
        let cell = to_grid(737_123.456_789);
        assert!((from_grid(cell) - 737_123.456_789).abs() <= GRID / 2.0);
        assert_eq!(
            to_grid(from_grid(cell)),
            cell,
            "a grid point is a fixed point"
        );
        assert_eq!(to_grid(f64::NAN), 0);
        assert_eq!(to_grid(f64::INFINITY), i32::MAX);
    }

    #[test]
    fn a_query_holds_exactly_the_cells_inside_it() {
        let entry = query(Rect::new([GRID * 0.5, 0.0], [GRID * 2.5, GRID]), Zooms::ALL);
        assert_eq!((entry.min[0], entry.max[0]), (1, 2));
        let thin = query(Rect::new([GRID * 0.2, 0.0], [GRID * 0.8, 0.0]), Zooms::ALL);
        assert!(thin.min[0] > thin.max[0], "holds no cell, so meets nothing");
    }
}
