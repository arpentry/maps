//! Tiles: where each lies in the world, and how large a pixel is at a zoom.

use std::ops::RangeInclusive;

use arpentry_collection::Rect;
use arpentry_collection::mercator::WORLD;
use arpentry_pmtiles::TileCoord;

/// The width of a tile in pixels. Every tolerance, distance and threshold that depends on
/// the scale is given in pixels of a tile this wide.
pub const TILE_PIXELS: f64 = 512.0;

/// The width of a tile at a zoom, in metres.
#[must_use]
pub fn width(zoom: u8) -> f64 {
    WORLD / 2f64.powi(i32::from(zoom))
}

/// The size of a pixel at a zoom, in metres.
#[must_use]
pub fn pixel(zoom: u8) -> f64 {
    width(zoom) / TILE_PIXELS
}

/// The square the world is, in metres: the area of the one tile of zoom 0.
#[must_use]
pub fn world() -> Rect {
    Rect::new([-WORLD / 2.0, -WORLD / 2.0], [WORLD / 2.0, WORLD / 2.0])
}

/// The square a tile covers, in metres. Rows count down from the north.
#[must_use]
pub fn area(coord: TileCoord) -> Rect {
    let width = width(coord.z());
    let west = -WORLD / 2.0 + f64::from(coord.x()) * width;
    let north = WORLD / 2.0 - f64::from(coord.y()) * width;
    Rect::new([west, north - width], [west + width, north])
}

/// A rectangle grown by a margin on every side.
#[must_use]
pub fn grow(rect: Rect, by: f64) -> Rect {
    Rect::new(
        [rect.min[0] - by, rect.min[1] - by],
        [rect.max[0] + by, rect.max[1] + by],
    )
}

/// The intersection of two rectangles, or `None` when they do not meet.
#[must_use]
pub fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let min = [a.min[0].max(b.min[0]), a.min[1].max(b.min[1])];
    let max = [a.max[0].min(b.max[0]), a.max[1].min(b.max[1])];
    (min[0] <= max[0] && min[1] <= max[1]).then(|| Rect::new(min, max))
}

/// Whether a point belongs to a tile. Edges are half-open, so that a point on the edge
/// between two tiles belongs to exactly one: the west and south edges are inside, the east
/// and north ones outside.
#[must_use]
pub fn owns(area: Rect, point: [f64; 2]) -> bool {
    area.min[0] <= point[0]
        && point[0] < area.max[0]
        && area.min[1] <= point[1]
        && point[1] < area.max[1]
}

/// The columns and rows of the tiles at a zoom whose area, grown by `buffer` metres,
/// meets a rectangle; `None` when it lies outside the world.
///
/// A superset by a hair: a tile whose buffered edge only touches the rectangle is included
/// even when rounding says it misses, because a caller asking which tiles a feature can
/// reach must never be told fewer than there are.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped into the columns of the zoom before the cast"
)]
pub fn span(
    rect: Rect,
    zoom: u8,
    buffer: f64,
) -> Option<(RangeInclusive<u32>, RangeInclusive<u32>)> {
    let width = width(zoom);
    let count = 2f64.powi(i32::from(zoom));
    let slack = width * 1e-9;
    // A buffered tile [i w - b, (i + 1) w + b] meets [low, high] when
    // (low - b) / w - 1 <= i <= (high + b) / w.
    let range = |low: f64, high: f64| {
        let first = ((low - buffer - slack) / width - 1.0).ceil().max(0.0);
        let last = ((high + buffer + slack) / width).floor().min(count - 1.0);
        (first <= last).then_some(first as u32..=last as u32)
    };
    let columns = range(rect.min[0] + WORLD / 2.0, rect.max[0] + WORLD / 2.0)?;
    let rows = range(WORLD / 2.0 - rect.max[1], WORLD / 2.0 - rect.min[1])?;
    Some((columns, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn coord(z: u8, x: u32, y: u32) -> TileCoord {
        TileCoord::new(z, x, y).unwrap()
    }

    #[test]
    fn the_tile_of_zoom_zero_is_the_world() {
        let world = area(coord(0, 0, 0));
        assert_eq!(world, self::world());
        assert_eq!(
            world,
            Rect::new([-WORLD / 2.0, -WORLD / 2.0], [WORLD / 2.0, WORLD / 2.0])
        );
        assert!((pixel(0) - 78_271.516_964).abs() < 1e-3);
    }

    #[test]
    fn rows_count_down_from_the_north() {
        let north_west = area(coord(1, 0, 0));
        assert!(north_west.min[0] < 0.0 && north_west.min[1] >= 0.0);
        let south_east = area(coord(1, 1, 1));
        assert!(south_east.min[0] >= 0.0 && south_east.max[1] <= 0.0);
    }

    #[test]
    fn a_point_on_an_edge_belongs_to_one_tile() {
        let left = area(coord(1, 0, 1));
        let right = area(coord(1, 1, 1));
        let on_edge = [0.0, -1000.0];
        assert!(!owns(left, on_edge));
        assert!(owns(right, on_edge));
    }

    #[test]
    fn a_span_holds_every_tile_whose_buffered_area_meets() {
        let tile = area(coord(4, 5, 6));
        let inside = grow(
            Rect::point([
                f64::midpoint(tile.min[0], tile.max[0]),
                f64::midpoint(tile.min[1], tile.max[1]),
            ]),
            1.0,
        );
        assert_eq!(span(inside, 4, 0.0), Some((5..=5, 6..=6)));
        let near_edge = Rect::point([tile.max[0] + 10.0, tile.min[1] + 10.0]);
        assert_eq!(span(near_edge, 4, 0.0), Some((6..=6, 6..=6)));
        // Ten metres inside the south edge, so the tile below reaches it too.
        assert_eq!(span(near_edge, 4, 20.0), Some((5..=6, 6..=7)));
        let everywhere = Rect::new([-1e9, -1e9], [1e9, 1e9]);
        assert_eq!(span(everywhere, 2, 0.0), Some((0..=3, 0..=3)));
    }
}
