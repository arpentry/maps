//! Placing the point a label stands on.

use geo::{
    Area, Euclidean, Geometry, InteriorPoint, InterpolateLine, Length, LineString, Point, Polygon,
};

/// The one point a label or an icon for the geometry stands on, or `None` when it is empty.
///
/// - An area is labelled on a point inside it: a horseshoe or a courtyard has its centroid
///   outside, and a label standing off its own area names whatever is there instead. Of
///   several areas, the largest is labelled, being where a reader looks.
/// - A line is labelled halfway along its length, which is on the line wherever it bends.
///   Of several lines, the longest.
/// - A point is its own label, and several points are labelled on the first.
/// - A collection is labelled by its first member with the most dimensions, an area before
///   a line before a point.
#[must_use]
pub fn label_point(geometry: &Geometry<f64>) -> Option<Point<f64>> {
    match geometry {
        Geometry::Point(point) => Some(*point),
        Geometry::MultiPoint(points) => points.0.first().copied(),
        Geometry::Line(line) => Some(Euclidean.point_at_ratio_from_start(line, 0.5)),
        Geometry::LineString(line) => halfway(line),
        Geometry::MultiLineString(lines) => lines
            .iter()
            .max_by(|a, b| Euclidean.length(*a).total_cmp(&Euclidean.length(*b)))
            .and_then(halfway),
        Geometry::Polygon(polygon) => polygon.interior_point(),
        Geometry::MultiPolygon(polygons) => polygons
            .iter()
            .max_by(|a, b| a.unsigned_area().total_cmp(&b.unsigned_area()))
            .and_then(Polygon::interior_point),
        Geometry::Rect(rect) => Some(rect.interior_point()),
        Geometry::Triangle(triangle) => triangle.to_polygon().interior_point(),
        Geometry::GeometryCollection(members) => {
            // `max_by_key` would take the last of equals; the first is the stable choice.
            let mut best: Option<(u8, Point<f64>)> = None;
            for member in members {
                if let Some(point) = label_point(member) {
                    let rank = dimensions(member);
                    if best.is_none_or(|(known, _)| rank > known) {
                        best = Some((rank, point));
                    }
                }
            }
            best.map(|(_, point)| point)
        }
    }
}

/// The point halfway along a line, or its one position when it has no length.
fn halfway(line: &LineString<f64>) -> Option<Point<f64>> {
    Euclidean
        .point_at_ratio_from_start(line, 0.5)
        .or_else(|| line.0.first().copied().map(Point::from))
}

/// How many dimensions a geometry has, for ranking the members of a collection.
fn dimensions(geometry: &Geometry<f64>) -> u8 {
    match geometry {
        Geometry::Point(_) | Geometry::MultiPoint(_) => 0,
        Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => 1,
        Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => 2,
        Geometry::GeometryCollection(members) => members.iter().map(dimensions).max().unwrap_or(0),
    }
}

#[cfg(test)]
mod tests {
    use geo::{
        Contains, GeometryCollection, MultiLineString, MultiPolygon, line_string, point, polygon,
    };

    use super::*;

    #[test]
    fn labels_a_horseshoe_inside_itself() {
        // A U open to the north: its centroid falls in the gap between the arms.
        let horseshoe = polygon![
            (x: 0.0, y: 0.0),
            (x: 10.0, y: 0.0),
            (x: 10.0, y: 10.0),
            (x: 8.0, y: 10.0),
            (x: 8.0, y: 2.0),
            (x: 2.0, y: 2.0),
            (x: 2.0, y: 10.0),
            (x: 0.0, y: 10.0),
        ];
        let label = label_point(&horseshoe.clone().into()).unwrap();
        assert!(horseshoe.contains(&label), "{label:?}");
    }

    #[test]
    fn labels_the_largest_area() {
        let areas = MultiPolygon::new(vec![
            polygon![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0), (x: 0.0, y: 1.0)],
            polygon![(x: 10.0, y: 0.0), (x: 20.0, y: 0.0), (x: 20.0, y: 10.0), (x: 10.0, y: 10.0)],
        ]);
        let label = label_point(&areas.clone().into()).unwrap();
        assert!(areas.0[1].contains(&label));
    }

    #[test]
    fn labels_a_line_halfway_along_it() {
        let bend: Geometry<f64> =
            line_string![(x: 0.0, y: 0.0), (x: 4.0, y: 0.0), (x: 4.0, y: 4.0)].into();
        assert_eq!(label_point(&bend), Some(point!(x: 4.0, y: 0.0)));

        let lines: Geometry<f64> = MultiLineString::new(vec![
            line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0)],
            line_string![(x: 0.0, y: 5.0), (x: 10.0, y: 5.0)],
        ])
        .into();
        assert_eq!(
            label_point(&lines),
            Some(point!(x: 5.0, y: 5.0)),
            "the longest"
        );

        let dot: Geometry<f64> = line_string![(x: 3.0, y: 3.0), (x: 3.0, y: 3.0)].into();
        assert_eq!(label_point(&dot), Some(point!(x: 3.0, y: 3.0)));
    }

    #[test]
    fn labels_points_on_themselves() {
        let point: Geometry<f64> = point!(x: 1.0, y: 2.0).into();
        assert_eq!(label_point(&point), Some(point!(x: 1.0, y: 2.0)));
        let empty: Geometry<f64> = LineString::<f64>::new(vec![]).into();
        assert_eq!(label_point(&empty), None);
    }

    #[test]
    fn labels_a_collection_by_its_area_first() {
        let square = polygon![(x: 10.0, y: 10.0), (x: 12.0, y: 10.0), (x: 12.0, y: 12.0), (x: 10.0, y: 12.0)];
        let collection = Geometry::GeometryCollection(GeometryCollection(vec![
            point!(x: 0.0, y: 0.0).into(),
            line_string![(x: 0.0, y: 0.0), (x: 2.0, y: 0.0)].into(),
            square.clone().into(),
        ]));
        assert!(square.contains(&label_point(&collection).unwrap()));
    }
}
