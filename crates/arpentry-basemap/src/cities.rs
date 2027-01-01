//! The cities on a map of a country or larger, and the room each piece of the screen gives
//! their names.
//!
//! The [`LADDER`](crate::LADDER) names a settlement from the zoom its rank reaches, and one bar
//! for the whole world cannot serve a crowded country and an empty one at once. China maps its
//! cities as prefectures, each counting the countryside round it, so the tiles over eastern
//! China carried some two hundred cities at zooms 3 and 4 where about fifty are placed; North
//! America counts the people of the city proper, and had New York alone at zoom 2.
//!
//! So below zoom 8 the screen is cut into cells of [`CELL`] pixels, and a city is named from
//! the first zoom at which it is one of the [`PER_CELL`] best ranked of its cell: the tiles
//! over eastern China carry no more than three a cell, and the cells over the plains of North
//! America name the best they hold. The ladder still says what a city must be worth to be
//! named at a zoom at all, a zoom earlier than it would name it alone, so that the town that
//! is the best of an empty cell over the Sahara waits for a map of its country.
//!
//! The cells of a zoom are the quarters of those of the zoom before, so a city among the best
//! of its cell is among the best of the smaller cell that holds it a zoom later, which has
//! fewer rivals in it: once named, a city stays named as the map is zoomed in. From zoom 8,
//! where `point_place` names places on the ground they cover, every city is named, as the
//! ladder alone names it there.
//!
//! The rule is the label grid Planetiler thins points by, a limit on how many each square of a
//! tile keeps, worked out here once for every zoom when the points are derived rather than
//! for each tile as it is drawn.

use std::cmp::Ordering;

use arpentry_collection::mercator::WORLD;
use arpentry_collection::{Feature, FeatureRef, Rect, Value, Zooms};
use arpentry_pipeline::Probes;
use arpentry_pipeline::tile::pixel;

/// The collection of the cities as the ladder names them, which only the recipe of
/// [`POINTS`] reads: its input, and the rivals it looks for in each cell.
pub(crate) const CITIES: &str = "city";

/// The collection of the cities as the map names them, with the zoom their cell has room for
/// them from. Every other point is in `point.node` or `point.area`.
pub(crate) const POINTS: &str = "point.city";

/// The places that are cities when the ladder names them early enough: what `point_city`
/// draws as a dot and a name below zoom 8.
const SETTLEMENTS: [&str; 4] = ["city", "town", "village", "municipality"];

/// The side of a cell, in pixels: a quarter of a tile's, so that a tile is sixteen cells.
const CELL: f64 = 128.0;

/// How many cities a cell names, so forty-eight at most to a tile: the busiest tiles over
/// eastern China carried two hundred and had room for some fifty beside the names of the
/// countries and the states, and those over Europe for some thirty.
const PER_CELL: usize = 3;

/// The first zoom a city is named at.
const FIRST: u8 = 2;

/// The last zoom the cells hold a city back at, the last before `point_place` names places
/// on the ground they cover. A city is named at the next one whatever its cell holds.
const LAST: u8 = 7;

/// How many zooms before the ladder a city may be named when its cell has room for it. The
/// ladder was set to keep the crowded tiles in bounds, which the cells do now, and one zoom
/// lets the cities of an empty cell in without naming every town of a desert.
const EARLIER: u8 = 1;

/// How far a city looks for its rivals: the side of the largest cell, which holds the city
/// wherever in the cell it stands.
pub(crate) fn reach() -> f64 {
    CELL * pixel(FIRST)
}

/// Whether a kind of place is a settlement, which is a city when the ladder names it early
/// enough.
pub(crate) fn is_settlement(place: Option<&str>) -> bool {
    place.is_some_and(|place| SETTLEMENTS.contains(&place))
}

/// Whether a point is a city: a settlement the ladder names by zoom 8, so that a zoom earlier,
/// within the cells' zooms, its name may contend with its neighbours' for room.
pub(crate) fn is_city(point: &Feature) -> bool {
    is_settlement(point.get("place").and_then(Value::as_str)) && point.zooms.min() <= LAST + EARLIER
}

/// A city of [`CITIES`], named from the first zoom its cell has room for it at, and never more
/// than a zoom ahead of the ladder.
///
/// The cells nest, so the zooms with room are those from some zoom on: they are looked at from
/// the last, whose cells are the smallest and the cheapest to search, until a cell holds
/// [`PER_CELL`] cities that outrank this one.
pub(crate) fn thin(city: &FeatureRef<'_>, probes: &Probes<'_>) -> Feature {
    let at = city.envelope().min;
    let floor = city.zooms().min().saturating_sub(EARLIER).max(FIRST);
    let mut from = LAST + 1;
    for zoom in (floor..=LAST).rev() {
        let cell = Cell::holding(at, zoom);
        let rivals = probes
            .query(CITIES, cell.area())
            .filter(|rival| Cell::holding(rival.envelope().min, zoom) == cell)
            .filter(|rival| outranks(rival, city))
            .take(PER_CELL)
            .count();
        if rivals == PER_CELL {
            break;
        }
        from = zoom;
    }
    city.to_owned()
        .with_zooms(Zooms::new(from, Zooms::ALL.end()).unwrap_or(Zooms::ALL))
}

/// Whether one city outranks another: by its rank, and between two of one rank by being
/// mapped first, so that a cell never names four of a tie and the same three every time.
fn outranks(one: &FeatureRef<'_>, other: &FeatureRef<'_>) -> bool {
    let rank = |city: &FeatureRef<'_>| {
        city.get("rank")
            .and_then(|rank| rank.as_f64())
            .unwrap_or(0.0)
    };
    rank(one)
        .total_cmp(&rank(other))
        .then_with(|| other.id().cmp(&one.id()))
        == Ordering::Greater
}

/// A square of the screen at a zoom, [`CELL`] pixels on a side, on the grid of the tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    zoom: u8,
    /// Counted from the west edge of the world.
    column: i64,
    /// Counted from the south edge of the world.
    row: i64,
}

impl Cell {
    /// The cell a point lies in, a point on an edge lying in the cell east or north of it.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a point of the world lies in one of at most 512 cells across, at zoom 7"
    )]
    fn holding(at: [f64; 2], zoom: u8) -> Self {
        let side = side(zoom);
        let index = |metres: f64| ((metres + WORLD / 2.0) / side).floor() as i64;
        Self {
            zoom,
            column: index(at[0]),
            row: index(at[1]),
        }
    }

    /// The square it covers, in metres, edges included: what finds the cities that may lie in
    /// it, which [`holding`](Self::holding) then tells apart from those of the cells beside it.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a cell's index is a whole number of at most 512, which a float holds exactly"
    )]
    fn area(self) -> Rect {
        let side = side(self.zoom);
        let west = -WORLD / 2.0 + self.column as f64 * side;
        let south = -WORLD / 2.0 + self.row as f64 * side;
        Rect::new([west, south], [west + side, south + side])
    }
}

/// The side of a cell at a zoom, in metres.
fn side(zoom: u8) -> f64 {
    CELL * pixel(zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cell is one of the four quarters of the cell of the zoom before: what the city that
    /// is among the best of a cell staying among the best of the cell within it rests on. The
    /// side of a cell is the world's width over a power of two, so this holds exactly, at an
    /// edge as anywhere, where the corners worked out from the indices may differ by a hair.
    #[test]
    fn a_cell_lies_within_the_cell_of_the_zoom_before() {
        let edge = -WORLD / 2.0 + 37.0 * side(LAST);
        for at in [
            [0.0, 0.0],
            [-WORLD / 2.0, -WORLD / 2.0],
            [256_101.5, 5_861_042.0],
            [-11_131_949.0, 4_865_942.0],
            [13_358_338.0, -3_503_549.0],
            [edge, edge],
            [edge - 1e-6, edge + 1e-6],
        ] {
            for zoom in FIRST..LAST {
                let outer = Cell::holding(at, zoom);
                let inner = Cell::holding(at, zoom + 1);
                assert_eq!(inner.column.div_euclid(2), outer.column, "{at:?} at {zoom}");
                assert_eq!(inner.row.div_euclid(2), outer.row, "{at:?} at {zoom}");
            }
        }
    }

    #[test]
    fn a_point_lies_in_the_cell_it_is_held_by() {
        let at = [256_101.5, 5_861_042.0];
        for zoom in FIRST..=LAST {
            let cell = Cell::holding(at, zoom);
            assert!(cell.area().contains(Rect::point(at)));
            assert!((cell.area().max[0] - cell.area().min[0] - side(zoom)).abs() < 1e-6);
        }
        // A tile is four cells across.
        assert!((side(3) * 4.0 - arpentry_pipeline::tile::width(3)).abs() < 1e-6);
    }

    #[test]
    fn a_point_on_an_edge_lies_in_one_cell() {
        let zoom = 4;
        let edge = -WORLD / 2.0 + 37.0 * side(zoom);
        let east = Cell::holding([edge, 0.0], zoom);
        let west = Cell::holding([edge - 1.0, 0.0], zoom);
        assert_eq!(east.column, west.column + 1);
        assert!((east.area().min[0] - edge).abs() < 1e-6);
    }
}
