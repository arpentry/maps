//! How big a geometry is.

use geo::line_measures::{Euclidean, Length};
use geo::{Area, Geometry};

/// The area a geometry covers, never negative, in the square of its units.
///
/// Points and lines cover none. A collection covers what its members do, summed: members
/// are assumed not to overlap, which is what every producer in this crate guarantees.
#[must_use]
pub fn area(geometry: &Geometry<f64>) -> f64 {
    match geometry {
        Geometry::Polygon(polygon) => polygon.unsigned_area(),
        Geometry::MultiPolygon(polygons) => polygons.unsigned_area(),
        Geometry::Rect(rect) => rect.unsigned_area(),
        Geometry::Triangle(triangle) => triangle.unsigned_area(),
        Geometry::GeometryCollection(members) => members.iter().map(area).sum(),
        Geometry::Point(_)
        | Geometry::MultiPoint(_)
        | Geometry::Line(_)
        | Geometry::LineString(_)
        | Geometry::MultiLineString(_) => 0.0,
    }
}

/// The length of a geometry's lines, in its units.
///
/// Only lines have a length. The perimeter of an area is not its length: a threshold on
/// length is a threshold on how far a line runs, and an area would pass it by being large,
/// not by being long. Points and areas therefore measure zero.
#[must_use]
pub fn length(geometry: &Geometry<f64>) -> f64 {
    match geometry {
        Geometry::Line(line) => Euclidean.length(line),
        Geometry::LineString(line) => Euclidean.length(line),
        Geometry::MultiLineString(lines) => Euclidean.length(lines),
        Geometry::GeometryCollection(members) => members.iter().map(length).sum(),
        Geometry::Point(_)
        | Geometry::MultiPoint(_)
        | Geometry::Polygon(_)
        | Geometry::MultiPolygon(_)
        | Geometry::Rect(_)
        | Geometry::Triangle(_) => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use geo::{GeometryCollection, line_string, point, polygon};

    use super::*;

    #[test]
    fn measures_areas_and_lines_apart() {
        let square: Geometry<f64> =
            polygon![(x: 0.0, y: 0.0), (x: 0.0, y: 2.0), (x: 2.0, y: 2.0), (x: 2.0, y: 0.0)].into();
        let line: Geometry<f64> = line_string![(x: 0.0, y: 0.0), (x: 3.0, y: 4.0)].into();
        let point: Geometry<f64> = point!(x: 1.0, y: 1.0).into();

        assert_eq!(area(&square), 4.0, "whichever way the ring winds");
        assert_eq!(length(&square), 0.0, "a perimeter is not a length");
        assert_eq!(length(&line), 5.0);
        assert_eq!(area(&line), 0.0);
        assert_eq!(area(&point), 0.0);
        assert_eq!(length(&point), 0.0);

        let both = Geometry::GeometryCollection(GeometryCollection(vec![square, line]));
        assert_eq!(area(&both), 4.0);
        assert_eq!(length(&both), 5.0);
    }
}
