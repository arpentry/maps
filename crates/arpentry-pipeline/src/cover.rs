//! Where a geometry lies over a grid of cells, decided once: inside it, outside it, or on
//! one of its edges.
//!
//! A tile stretched from an ancestor is cut out of it, and cutting asks of every vertex of
//! every feature where it lies against the child's window. An ocean floor is one polygon
//! of thousands of vertices, and a window deep inside it is cut the same way as one on its
//! shore, four thousand times per ancestor. A mask answers most of those cuts without
//! looking at a vertex: a window whose cells are all inside is the window, whole; one
//! whose cells are all outside is nothing; only one on an edge is cut.

use std::ops::RangeInclusive;

use geo::winding_order::WindingOrder;
use geo::{BoundingRect, Coord, Geometry, LineString, Polygon, Rect, Winding};

/// A square grid of cells over a range of coordinates, the same on both axes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Grid {
    low: f64,
    cell: f64,
    side: u32,
}

/// What a mask says of one cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Outside,
    Inside,
    /// An edge passes through the cell, or may: what is known of it is that it is not
    /// wholly inside or wholly outside.
    Edge,
}

/// Where a geometry lies over the cells its envelope meets. Cells beyond are outside.
#[derive(Clone, Debug)]
pub(crate) struct Mask {
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
    states: Vec<State>,
}

/// What a mask says of a block of cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cover {
    /// Every cell is outside: the geometry misses the block.
    Missed,
    /// Every cell is inside a polygon: the block is covered whole.
    Covered,
    /// An edge may pass through the block.
    Mixed,
}

impl Grid {
    /// `side` cells across `low..high`, on each axis.
    pub(crate) fn new(low: f64, high: f64, side: u32) -> Self {
        Self {
            low,
            cell: (high - low) / f64::from(side),
            side,
        }
    }

    /// The cell a coordinate falls in, clamped to the grid.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to the grid's cells before the cast"
    )]
    fn cell_of(&self, value: f64) -> u32 {
        let cell = ((value - self.low) / self.cell).floor();
        cell.clamp(0.0, f64::from(self.side - 1)) as u32
    }

    /// The centre of a cell along an axis.
    fn centre(&self, cell: u32) -> f64 {
        self.low + (f64::from(cell) + 0.5) * self.cell
    }

    /// The cells a window meets, on each axis.
    pub(crate) fn cells_of(&self, window: Rect<f64>) -> (RangeInclusive<u32>, RangeInclusive<u32>) {
        (
            self.cell_of(window.min().x)..=self.cell_of(window.max().x),
            self.cell_of(window.min().y)..=self.cell_of(window.max().y),
        )
    }

    /// The mask of a geometry, or `None` for one with no coordinates.
    ///
    /// A polygon's cells are inside where the cell's centre is inside its outline and in no
    /// hole, and on an edge wherever the envelope of a segment of any ring meets the cell:
    /// a cell no segment's envelope meets is crossed by no edge, so what holds at its centre
    /// holds throughout. Lines and points have edge cells and no inside.
    pub(crate) fn mask(&self, geometry: &Geometry<f64>) -> Option<Mask> {
        let bounds = geometry.bounding_rect()?;
        let (x0, x1) = (self.cell_of(bounds.min().x), self.cell_of(bounds.max().x));
        let (y0, y1) = (self.cell_of(bounds.min().y), self.cell_of(bounds.max().y));
        let mut mask = Mask {
            x0,
            y0,
            width: x1 - x0 + 1,
            height: y1 - y0 + 1,
            states: vec![State::Outside; ((x1 - x0 + 1) * (y1 - y0 + 1)) as usize],
        };
        self.paint(geometry, &mut mask);
        Some(mask)
    }

    fn paint(&self, geometry: &Geometry<f64>, mask: &mut Mask) {
        match geometry {
            Geometry::Point(point) => mask.set(
                self.cell_of(point.x()),
                self.cell_of(point.y()),
                State::Edge,
            ),
            Geometry::MultiPoint(points) => {
                for point in points {
                    mask.set(
                        self.cell_of(point.x()),
                        self.cell_of(point.y()),
                        State::Edge,
                    );
                }
            }
            Geometry::Line(line) => self.edges(&LineString::from(*line), mask),
            Geometry::LineString(line) => self.edges(line, mask),
            Geometry::MultiLineString(lines) => {
                for line in lines {
                    self.edges(line, mask);
                }
            }
            Geometry::Polygon(polygon) => self.polygon(polygon, mask),
            Geometry::MultiPolygon(polygons) => {
                for polygon in polygons {
                    self.polygon(polygon, mask);
                }
            }
            Geometry::Rect(rect) => self.polygon(&rect.to_polygon(), mask),
            Geometry::Triangle(triangle) => self.polygon(&triangle.to_polygon(), mask),
            Geometry::GeometryCollection(collection) => {
                for part in collection {
                    // Nothing is known of what a collection's parts make together, so the
                    // cells of each are edges, which only means they are cut.
                    if let Some(part) = self.mask(part) {
                        for (x, y) in part.cells() {
                            mask.set(x, y, State::Edge);
                        }
                    }
                }
            }
        }
    }

    /// Paints a polygon: inside where its outline's inside is in no hole, edges from every
    /// ring. Painted over what is there, a cell inside any polygon of a multipolygon is
    /// inside, and one on any edge is an edge.
    fn polygon(&self, polygon: &Polygon<f64>, mask: &mut Mask) {
        let mut own = Mask {
            x0: mask.x0,
            y0: mask.y0,
            width: mask.width,
            height: mask.height,
            states: vec![State::Outside; mask.states.len()],
        };
        self.ring(polygon.exterior(), &mut own);
        for hole in polygon.interiors() {
            let mut inner = Mask {
                x0: mask.x0,
                y0: mask.y0,
                width: mask.width,
                height: mask.height,
                states: vec![State::Outside; mask.states.len()],
            };
            self.ring(hole, &mut inner);
            for (cell, state) in own.states.iter_mut().zip(&inner.states) {
                match state {
                    State::Inside => *cell = State::Outside,
                    State::Edge => *cell = State::Edge,
                    State::Outside => {}
                }
            }
        }
        for (cell, state) in mask.states.iter_mut().zip(&own.states) {
            match (*cell, *state) {
                (State::Edge, _) | (_, State::Outside) => {}
                (_, State::Edge) => *cell = State::Edge,
                (_, State::Inside) => *cell = State::Inside,
            }
        }
    }

    /// Paints a ring: edges where its segments pass, inside where a cell's centre has an
    /// odd number of the ring's crossings to its left.
    fn ring(&self, ring: &LineString<f64>, mask: &mut Mask) {
        self.edges(ring, mask);
        // The segments that cross each row's centre line, so that a row asks only those.
        let mut by_row: Vec<Vec<(f64, f64, f64, f64)>> = vec![Vec::new(); mask.height as usize];
        for pair in ring.0.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (low, high) = (a.y.min(b.y), a.y.max(b.y));
            let (r0, r1) = (self.cell_of(low), self.cell_of(high));
            for row in r0.max(mask.y0)..=r1.min(mask.y0 + mask.height - 1) {
                by_row[(row - mask.y0) as usize].push((a.x, a.y, b.x, b.y));
            }
        }
        for row in 0..mask.height {
            let yc = self.centre(mask.y0 + row);
            let mut crossings: Vec<f64> = by_row[row as usize]
                .iter()
                .filter(|(_, ay, _, by)| (*ay <= yc) != (*by <= yc))
                .map(|(ax, ay, bx, by)| ax + (yc - ay) * (bx - ax) / (by - ay))
                .collect();
            crossings.sort_by(f64::total_cmp);
            for column in 0..mask.width {
                if mask.get(mask.x0 + column, mask.y0 + row) == State::Edge {
                    continue;
                }
                let xc = self.centre(mask.x0 + column);
                let left = crossings.partition_point(|x| *x < xc);
                if left % 2 == 1 {
                    mask.set(mask.x0 + column, mask.y0 + row, State::Inside);
                }
            }
        }
    }

    /// Marks as edges the cells the envelope of each segment meets.
    fn edges(&self, line: &LineString<f64>, mask: &mut Mask) {
        for pair in line.0.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let (x0, x1) = (self.cell_of(a.x.min(b.x)), self.cell_of(a.x.max(b.x)));
            let (y0, y1) = (self.cell_of(a.y.min(b.y)), self.cell_of(a.y.max(b.y)));
            for y in y0..=y1 {
                for x in x0..=x1 {
                    mask.set(x, y, State::Edge);
                }
            }
        }
        if line.0.len() == 1 {
            mask.set(
                self.cell_of(line.0[0].x),
                self.cell_of(line.0[0].y),
                State::Edge,
            );
        }
    }
}

impl Mask {
    fn get(&self, x: u32, y: u32) -> State {
        if x < self.x0 || y < self.y0 || x >= self.x0 + self.width || y >= self.y0 + self.height {
            return State::Outside;
        }
        self.states[((y - self.y0) * self.width + (x - self.x0)) as usize]
    }

    /// Sets a cell within the mask; a cell beyond it is left outside.
    fn set(&mut self, x: u32, y: u32, state: State) {
        if x >= self.x0 && y >= self.y0 && x < self.x0 + self.width && y < self.y0 + self.height {
            self.states[((y - self.y0) * self.width + (x - self.x0)) as usize] = state;
        }
    }

    /// The cells that are not outside.
    pub(crate) fn cells(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.states.iter().enumerate().filter_map(|(at, state)| {
            let at = u32::try_from(at).ok()?;
            (*state != State::Outside)
                .then_some((self.x0 + at % self.width, self.y0 + at / self.width))
        })
    }

    /// What the mask says of a block of cells.
    pub(crate) fn cover(&self, columns: RangeInclusive<u32>, rows: RangeInclusive<u32>) -> Cover {
        let (mut inside, mut outside) = (false, false);
        for y in rows {
            for x in columns.clone() {
                match self.get(x, y) {
                    State::Edge => return Cover::Mixed,
                    State::Inside => inside = true,
                    State::Outside => outside = true,
                }
            }
        }
        match (inside, outside) {
            (true, false) => Cover::Covered,
            (false, _) => Cover::Missed,
            (true, true) => Cover::Mixed,
        }
    }
}

/// The corners of a window as a ring wound this way, so that it is the ring a cut of an
/// outline wound this way around the window would give.
pub(crate) fn square(window: Rect<f64>, winding: WindingOrder) -> LineString<f64> {
    let (min, max) = (window.min(), window.max());
    let mut ring = LineString::new(vec![
        min,
        Coord { x: max.x, y: min.y },
        max,
        Coord { x: min.x, y: max.y },
        min,
    ]);
    if ring.winding_order() != Some(winding) {
        ring.0.reverse();
    }
    ring
}

#[cfg(test)]
mod tests {
    use geo::{line_string, polygon};

    use super::*;

    fn grid() -> Grid {
        Grid::new(0.0, 100.0, 10)
    }

    #[test]
    fn a_polygon_covers_the_cells_inside_it_and_edges_the_ones_on_its_ring() {
        let square: Geometry<f64> =
            polygon![(x: 10.0, y: 10.0), (x: 70.0, y: 10.0), (x: 70.0, y: 70.0), (x: 10.0, y: 70.0)]
                .into();
        let mask = grid().mask(&square).unwrap();
        assert_eq!(mask.cover(3..=4, 3..=4), Cover::Covered);
        assert_eq!(
            mask.cover(1..=1, 1..=1),
            Cover::Mixed,
            "the ring passes here"
        );
        assert_eq!(mask.cover(8..=9, 8..=9), Cover::Missed);
        assert_eq!(mask.cover(0..=9, 0..=9), Cover::Mixed);
    }

    #[test]
    fn a_hole_is_outside_and_its_rim_an_edge() {
        let donut: Geometry<f64> = polygon!(
            exterior: [(x: 0.0, y: 0.0), (x: 100.0, y: 0.0), (x: 100.0, y: 100.0), (x: 0.0, y: 100.0)],
            interiors: [[(x: 30.0, y: 30.0), (x: 70.0, y: 30.0), (x: 70.0, y: 70.0), (x: 30.0, y: 70.0)]],
        )
        .into();
        let mask = grid().mask(&donut).unwrap();
        assert_eq!(mask.cover(4..=5, 4..=5), Cover::Missed, "inside the hole");
        assert_eq!(
            mask.cover(1..=1, 4..=5),
            Cover::Covered,
            "between the rings"
        );
        assert_eq!(mask.cover(3..=3, 3..=3), Cover::Mixed, "on the hole's rim");
    }

    #[test]
    fn a_line_has_edges_and_no_inside() {
        let line: Geometry<f64> = line_string![(x: 5.0, y: 5.0), (x: 95.0, y: 5.0)].into();
        let mask = grid().mask(&line).unwrap();
        assert_eq!(mask.cover(0..=9, 0..=0), Cover::Mixed);
        assert_eq!(mask.cover(0..=9, 1..=9), Cover::Missed);
        assert_eq!(mask.cells().count(), 10);
    }

    #[test]
    fn the_square_is_wound_as_asked() {
        let window = Rect::new(Coord { x: 0.0, y: 0.0 }, Coord { x: 1.0, y: 1.0 });
        for winding in [WindingOrder::Clockwise, WindingOrder::CounterClockwise] {
            assert_eq!(square(window, winding).winding_order(), Some(winding));
        }
    }
}
