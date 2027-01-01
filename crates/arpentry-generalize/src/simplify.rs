//! Dropping the vertices a reader could not see.

use geo::{
    Coord, Geometry, GeometryCollection, LineString, MultiLineString, MultiPoint, MultiPolygon,
    Polygon, Simplify,
};

/// The geometry with every vertex closer than `tolerance` to the simplified shape removed,
/// by Douglas–Peucker, or `None` when nothing of it survives.
///
/// What survives is what can still be drawn as the kind of thing it was:
///
/// - a point always survives, and a multipoint while it has a point;
/// - a line survives while it runs between two distinct positions;
/// - a ring survives while it encloses an area: three distinct positions that are not all
///   on one line. A hole that collapses is filled; a polygon whose outline collapses is
///   gone, holes and all;
/// - a multi-geometry or a collection survives while any of its parts does, and loses the
///   parts that do not.
///
/// A tolerance of zero or less removes nothing, and only drops what was already dead.
///
/// The result is not repaired. Douglas–Peucker keeps every vertex it keeps exactly where it
/// was, so a ring stays closed and a line keeps its ends -- which is what lets the pieces of
/// a shape cut along a tile edge still meet there -- but it can make a ring cross itself or
/// a neighbour where the tolerance is wide against the shape. A renderer fills such a ring
/// by its winding and draws it acceptably; repairing every ring of every tile would cost
/// more than the artefact is worth.
#[must_use]
pub fn simplify(geometry: &Geometry<f64>, tolerance: f64) -> Option<Geometry<f64>> {
    match geometry {
        Geometry::Point(_) => Some(geometry.clone()),
        Geometry::MultiPoint(points) => {
            (!points.0.is_empty()).then(|| MultiPoint::new(points.0.clone()).into())
        }
        Geometry::Line(line) => simplify_line(&LineString::from(*line), tolerance).map(Into::into),
        Geometry::LineString(line) => simplify_line(line, tolerance).map(Into::into),
        Geometry::MultiLineString(lines) => {
            let lines: Vec<LineString<f64>> = lines
                .iter()
                .filter_map(|line| simplify_line(line, tolerance))
                .collect();
            (!lines.is_empty()).then(|| MultiLineString::new(lines).into())
        }
        Geometry::Polygon(polygon) => simplify_polygon(polygon, tolerance).map(Into::into),
        Geometry::MultiPolygon(polygons) => {
            let polygons: Vec<Polygon<f64>> = polygons
                .iter()
                .filter_map(|polygon| simplify_polygon(polygon, tolerance))
                .collect();
            (!polygons.is_empty()).then(|| MultiPolygon::new(polygons).into())
        }
        Geometry::Rect(rect) => simplify_polygon(&rect.to_polygon(), tolerance).map(Into::into),
        Geometry::Triangle(triangle) => {
            simplify_polygon(&triangle.to_polygon(), tolerance).map(Into::into)
        }
        Geometry::GeometryCollection(members) => {
            let members: Vec<Geometry<f64>> = members
                .iter()
                .filter_map(|member| simplify(member, tolerance))
                .collect();
            (!members.is_empty())
                .then_some(Geometry::GeometryCollection(GeometryCollection(members)))
        }
    }
}

fn simplify_line(line: &LineString<f64>, tolerance: f64) -> Option<LineString<f64>> {
    let simplified = deduplicated(simplified(line, tolerance));
    (simplified.0.len() >= 2).then_some(simplified)
}

fn simplify_polygon(polygon: &Polygon<f64>, tolerance: f64) -> Option<Polygon<f64>> {
    let exterior = simplify_ring(polygon.exterior(), tolerance)?;
    let interiors = polygon
        .interiors()
        .iter()
        .filter_map(|ring| simplify_ring(ring, tolerance))
        .collect();
    Some(Polygon::new(exterior, interiors))
}

/// A ring simplified, or `None` once it no longer encloses anything.
fn simplify_ring(ring: &LineString<f64>, tolerance: f64) -> Option<LineString<f64>> {
    let simplified = deduplicated(simplified(ring, tolerance));
    // Four positions, the last repeating the first, is the least a ring can be; fewer is a
    // line folded back on itself. Three distinct positions on one line enclose nothing
    // either, and a decoder would read the zero area as neither an outline nor a hole.
    (simplified.0.len() >= 4 && simplified.is_closed() && doubled_area(&simplified.0) != 0.0)
        .then_some(simplified)
}

/// The line simplified, or as it is when there is nothing to remove.
///
/// geo reads a tolerance of zero as "remove nothing", but the explicit test saves the
/// allocation and states the contract in this crate's own terms.
fn simplified(line: &LineString<f64>, tolerance: f64) -> LineString<f64> {
    if tolerance > 0.0 {
        line.simplify(tolerance)
    } else {
        line.clone()
    }
}

/// The line without consecutive repeats of a position, which a simplification can leave
/// behind and which count as one vertex, not two.
fn deduplicated(mut line: LineString<f64>) -> LineString<f64> {
    line.0.dedup();
    line
}

/// Twice the signed area of a closed ring, by the surveyor's formula.
fn doubled_area(ring: &[Coord<f64>]) -> f64 {
    ring.windows(2)
        .map(|pair| pair[0].x * pair[1].y - pair[1].x * pair[0].y)
        .sum()
}

#[cfg(test)]
mod tests {
    use geo::{line_string, point, polygon};

    use super::*;

    #[test]
    fn a_point_always_survives() {
        let point: Geometry<f64> = point!(x: 1.0, y: 2.0).into();
        assert_eq!(simplify(&point, 100.0), Some(point));
        let empty: Geometry<f64> = MultiPoint::<f64>::new(vec![]).into();
        assert_eq!(simplify(&empty, 1.0), None);
    }

    #[test]
    fn drops_the_vertices_within_the_tolerance() {
        let line: Geometry<f64> = line_string![
            (x: 0.0, y: 0.0),
            (x: 5.0, y: 0.1),
            (x: 10.0, y: 0.0),
            (x: 10.0, y: 10.0),
        ]
        .into();
        assert_eq!(
            simplify(&line, 1.0),
            Some(line_string![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0)].into())
        );
    }

    #[test]
    fn a_line_survives_while_its_ends_are_apart() {
        let wiggle: Geometry<f64> =
            line_string![(x: 0.0, y: 0.0), (x: 0.5, y: 0.2), (x: 1.0, y: 0.0)].into();
        assert_eq!(
            simplify(&wiggle, 10.0),
            Some(line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0)].into()),
            "the ends are always kept"
        );
        let dot: Geometry<f64> = line_string![(x: 1.0, y: 1.0), (x: 1.0, y: 1.0)].into();
        assert_eq!(simplify(&dot, 0.0), None, "one position is not a line");
    }

    #[test]
    fn a_ring_that_collapses_is_dropped() {
        let sliver: Geometry<f64> =
            polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 0.1), (x: 0.0, y: 0.1)]
                .into();
        assert_eq!(simplify(&sliver, 1.0), None);

        let flat: Geometry<f64> =
            polygon![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 2.0, y: 0.0), (x: 0.0, y: 0.0)].into();
        assert_eq!(simplify(&flat, 0.0), None, "three positions on one line");
    }

    #[test]
    fn a_hole_that_collapses_is_filled() {
        let square = polygon!(
            exterior: [(x: 0.0, y: 0.0), (x: 100.0, y: 0.0), (x: 100.0, y: 100.0), (x: 0.0, y: 100.0)],
            interiors: [
                [(x: 10.0, y: 10.0), (x: 11.0, y: 10.0), (x: 11.0, y: 10.5), (x: 10.0, y: 10.5)],
                [(x: 40.0, y: 40.0), (x: 60.0, y: 40.0), (x: 60.0, y: 60.0), (x: 40.0, y: 60.0)],
            ],
        );
        let Some(Geometry::Polygon(simplified)) = simplify(&square.into(), 2.0) else {
            panic!("the outline survives");
        };
        assert_eq!(simplified.interiors().len(), 1, "the large hole is kept");
        assert_eq!(simplified.exterior().0.len(), 5);
    }

    #[test]
    fn a_multi_geometry_keeps_the_parts_that_survive() {
        let polygons: Geometry<f64> = MultiPolygon::new(vec![
            polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0), (x: 0.0, y: 10.0)],
            polygon![(x: 20.0, y: 0.0), (x: 20.5, y: 0.0), (x: 20.5, y: 0.5), (x: 20.0, y: 0.5)],
        ])
        .into();
        let Some(Geometry::MultiPolygon(kept)) = simplify(&polygons, 1.0) else {
            panic!("the large square survives");
        };
        assert_eq!(kept.0.len(), 1);

        let lines: Geometry<f64> = MultiLineString::new(vec![
            line_string![(x: 0.0, y: 0.0), (x: 0.0, y: 0.0)],
            line_string![(x: 0.0, y: 0.0), (x: 5.0, y: 0.0)],
        ])
        .into();
        assert_eq!(
            simplify(&lines, 1.0),
            Some(
                MultiLineString::new(vec![line_string![(x: 0.0, y: 0.0), (x: 5.0, y: 0.0)]]).into()
            )
        );
    }

    #[test]
    fn a_closed_line_stays_closed() {
        let loop_: Geometry<f64> = line_string![
            (x: 0.0, y: 0.0),
            (x: 10.0, y: 0.0),
            (x: 10.0, y: 10.0),
            (x: 0.0, y: 10.0),
            (x: 0.0, y: 0.0),
        ]
        .into();
        let Some(Geometry::LineString(simplified)) = simplify(&loop_, 1.0) else {
            panic!("the loop survives");
        };
        assert!(simplified.is_closed());
        assert_eq!(simplified.0.len(), 5);
    }
}
