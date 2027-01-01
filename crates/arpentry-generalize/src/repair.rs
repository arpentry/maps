//! Making polygons valid again.

use geo::algorithm::bool_ops::FillRule;
use geo::{BooleanOps, MultiPolygon, OpType};

/// The valid polygons that describe what a set of rings encloses.
///
/// Simplifying a valid polygon can leave a ring crossing itself, and so can moving its
/// vertices onto a grid. A renderer draws such a ring as a fan of slivers, and a test of
/// containment against it gives nonsense. Uniting the rings through the boolean operations
/// re-nodes them wherever they cross.
///
/// What is inside is decided by the even-odd rule, which is how an OpenStreetMap
/// multipolygon is read: every ring crossed on the way in flips inside and outside, however
/// the rings wind. A ring that goes back on itself through a node encloses a hole, and a
/// figure eight is its two lobes. The rule is named here, and not left to a default, because
/// the other one reads the same rings differently: under non-zero a loop that winds the same
/// way as the ring around it is filled, and the hole is lost. What even-odd costs is that two
/// parts that overlap leave a hole where they do; the parts of a valid polygon do not.
///
/// The sweep behind the union is `n log n`, which is why this is the whole of the repair:
/// asking first whether a polygon is valid costs more than repairing it.
#[must_use]
pub fn repair(polygons: &MultiPolygon<f64>) -> MultiPolygon<f64> {
    polygons.boolean_op_with_fill_rule(
        &MultiPolygon::new(Vec::new()),
        OpType::Union,
        FillRule::EvenOdd,
    )
}

#[cfg(test)]
mod tests {
    use geo::{Area, Validation, polygon};

    use super::*;

    #[test]
    fn a_figure_eight_becomes_its_two_lobes() {
        let eight =
            polygon![(x: 0.0, y: 0.0), (x: 2.0, y: 2.0), (x: 2.0, y: 0.0), (x: 0.0, y: 2.0)];
        assert!(!eight.is_valid());
        let repaired = repair(&MultiPolygon::new(vec![eight]));
        assert!(repaired.is_valid());
        assert_eq!(repaired.0.len(), 2);
        assert!((repaired.unsigned_area() - 2.0).abs() < 1e-9);
    }

    /// The osm-testdata case of an outer ring going back on itself in a single node: the
    /// loop it makes inside is a hole, and it winds the same way as the ring around it.
    #[test]
    fn a_ring_going_back_on_itself_encloses_a_hole() {
        // Along the outline to the node at (4, 2), round a diamond inside and back through
        // the same node, then on along the outline.
        let ring = polygon![
            (x: 0.0, y: 0.0), (x: 4.0, y: 0.0), (x: 4.0, y: 2.0), (x: 3.0, y: 1.0),
            (x: 2.0, y: 2.0), (x: 3.0, y: 3.0), (x: 4.0, y: 2.0), (x: 4.0, y: 4.0),
            (x: 0.0, y: 4.0)
        ];
        let repaired = repair(&MultiPolygon::new(vec![ring]));
        assert!(repaired.is_valid());
        // The diamond has diagonals of two, so an area of two.
        let expected = 16.0 - 2.0;
        assert!(
            (repaired.unsigned_area() - expected).abs() < 1e-9,
            "{} instead of {expected}",
            repaired.unsigned_area()
        );
    }

    #[test]
    fn overlapping_parts_leave_a_hole_where_they_overlap() {
        let a = polygon![(x: 0.0, y: 0.0), (x: 2.0, y: 0.0), (x: 2.0, y: 2.0), (x: 0.0, y: 2.0)];
        let b = polygon![(x: 1.0, y: 1.0), (x: 3.0, y: 1.0), (x: 3.0, y: 3.0), (x: 1.0, y: 3.0)];
        let repaired = repair(&MultiPolygon::new(vec![a, b]));
        assert!(repaired.is_valid());
        assert!((repaired.unsigned_area() - 6.0).abs() < 1e-9);
    }
}
