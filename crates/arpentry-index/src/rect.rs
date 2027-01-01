//! Axis-aligned rectangles.

use bytemuck::{Pod, Zeroable};

/// An axis-aligned rectangle, and the only shape a spatial index here knows about.
///
/// An index does not need geometries, only their extents: a query answers which extents
/// meet the query's extent, and the caller tests the geometries that come back. Keeping
/// rectangles as the whole vocabulary is what keeps this crate independent of any geometry
/// library, and what lets one index serve points, lines and polygons alike.
///
/// The coordinates carry no units and no reference system. Both are the caller's to know:
/// an index over degrees and an index over Web Mercator metres are the same code, and mixing
/// them is a mistake this type cannot catch.
///
/// A rectangle is its bytes, so an index of them can be written to a file as it stands.
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Rect {
    /// The lower corner, one coordinate per axis.
    pub min: [f64; 2],
    /// The upper corner, one coordinate per axis.
    pub max: [f64; 2],
}

impl Rect {
    /// A rectangle from its corners.
    #[must_use]
    pub fn new(min: [f64; 2], max: [f64; 2]) -> Self {
        Self { min, max }
    }

    /// The rectangle a point occupies, which is the point.
    ///
    /// Indexing a point needs no special case: it is a rectangle of no extent, and every
    /// operation below already answers correctly for one.
    #[must_use]
    pub fn point(point: [f64; 2]) -> Self {
        Self {
            min: point,
            max: point,
        }
    }

    /// The smallest rectangle covering both.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])],
        }
    }

    /// Grows this rectangle to cover another.
    pub fn expand(&mut self, other: Self) {
        *self = self.union(other);
    }

    /// The point halfway along both axes.
    #[must_use]
    pub fn centre(self) -> [f64; 2] {
        [
            f64::midpoint(self.min[0], self.max[0]),
            f64::midpoint(self.min[1], self.max[1]),
        ]
    }

    /// The area, which an index compares to decide where a rectangle belongs.
    #[must_use]
    pub fn area(self) -> f64 {
        (self.max[0] - self.min[0]) * (self.max[1] - self.min[1])
    }

    /// Whether this rectangle covers another, boundary included.
    #[must_use]
    pub fn contains(self, other: Self) -> bool {
        other.min[0] >= self.min[0]
            && other.min[1] >= self.min[1]
            && other.max[0] <= self.max[0]
            && other.max[1] <= self.max[1]
    }

    /// Whether the two rectangles share any point, boundary included.
    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        other.min[0] <= self.max[0]
            && other.max[0] >= self.min[0]
            && other.min[1] <= self.max[1]
            && other.max[1] >= self.min[1]
    }

    /// The axis this rectangle is longest along, which is the one an index splits on.
    #[must_use]
    pub fn largest_axis(self) -> usize {
        usize::from(self.max[1] - self.min[1] > self.max[0] - self.min[0])
    }

    /// Whether this rectangle touches the boundary of another on any side.
    ///
    /// What tells an index whether removing a rectangle can shrink the one that covers it:
    /// a rectangle strictly inside contributes nothing to the cover, so taking it out
    /// changes nothing.
    ///
    /// The comparison is exact, and a tolerance would be wrong rather than safer. The
    /// question is not whether two coordinates are near each other but whether this
    /// rectangle is the one a covering rectangle was computed from, and a covering rectangle
    /// is a copy of the coordinate it took, not an approximation of it.
    #[must_use]
    #[expect(
        clippy::float_cmp,
        reason = "identity of a coordinate that was copied, not nearness of two computed ones"
    )]
    pub fn on_edge(self, other: Self) -> bool {
        self.min[0] == other.min[0]
            || self.min[1] == other.min[1]
            || self.max[0] == other.max[0]
            || self.max[1] == other.max[1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNIT: Rect = Rect {
        min: [0.0, 0.0],
        max: [1.0, 1.0],
    };

    #[test]
    fn the_centre_is_halfway_along_both_axes() {
        assert_eq!(UNIT.centre(), [0.5, 0.5]);
        assert_eq!(Rect::new([-4.0, 2.0], [6.0, 3.0]).centre(), [1.0, 2.5]);
        assert_eq!(Rect::point([7.0, -1.0]).centre(), [7.0, -1.0]);
    }

    #[test]
    fn a_point_is_a_rectangle_of_no_extent() {
        let point = Rect::point([0.5, 0.5]);
        assert_eq!(point.area(), 0.0);
        assert!(UNIT.contains(point));
        assert!(UNIT.intersects(point));
    }

    #[test]
    fn touching_counts_as_intersecting() {
        let touching = Rect::new([1.0, 0.0], [2.0, 1.0]);
        assert!(UNIT.intersects(touching));
        assert!(!UNIT.contains(touching));

        let apart = Rect::new([1.5, 0.0], [2.0, 1.0]);
        assert!(!UNIT.intersects(apart));
    }

    #[test]
    fn a_union_covers_both() {
        let other = Rect::new([2.0, -1.0], [3.0, 0.5]);
        let union = UNIT.union(other);
        assert_eq!(union, Rect::new([0.0, -1.0], [3.0, 1.0]));
        assert!(union.contains(UNIT));
        assert!(union.contains(other));
    }

    #[test]
    fn the_largest_axis_is_the_longest_side() {
        assert_eq!(Rect::new([0.0, 0.0], [2.0, 1.0]).largest_axis(), 0);
        assert_eq!(Rect::new([0.0, 0.0], [1.0, 2.0]).largest_axis(), 1);
        assert_eq!(UNIT.largest_axis(), 0, "a tie takes the first axis");
    }

    #[test]
    fn only_a_rectangle_reaching_the_boundary_is_on_the_edge() {
        assert!(UNIT.on_edge(Rect::new([0.0, 0.25], [0.5, 0.75])));
        assert!(!UNIT.on_edge(Rect::new([0.25, 0.25], [0.75, 0.75])));
    }
}
