//! Cutting a geometry to a tile, in metres.

use arpentry_collection::Rect;
use geo::{BooleanOps, BoundingRect, Coord, Geometry, MultiLineString, MultiPoint, MultiPolygon};

use crate::tile;

/// The part of a geometry inside a tile's area, or `None` when nothing is.
///
/// Polygons are intersected with the area and lines cut by it, so the pieces two
/// neighbouring tiles keep meet exactly on the edge between them. A point is kept by the one
/// tile that owns it, edges being half-open, so that it is stored once.
#[must_use]
pub(crate) fn clip(geometry: Geometry<f64>, area: Rect) -> Option<Geometry<f64>> {
    let bounds = geometry.bounding_rect()?;
    let window = geo::Rect::new(
        Coord {
            x: area.min[0],
            y: area.min[1],
        },
        Coord {
            x: area.max[0],
            y: area.max[1],
        },
    );
    let disjoint = bounds.max().x < area.min[0]
        || bounds.min().x > area.max[0]
        || bounds.max().y < area.min[1]
        || bounds.min().y > area.max[1];
    let inside = bounds.min().x >= area.min[0]
        && bounds.max().x <= area.max[0]
        && bounds.min().y >= area.min[1]
        && bounds.max().y <= area.max[1];
    match geometry {
        Geometry::Point(point) => tile::owns(area, [point.x(), point.y()]).then_some(geometry),
        Geometry::MultiPoint(points) => {
            let kept: Vec<_> = points
                .into_iter()
                .filter(|point| tile::owns(area, [point.x(), point.y()]))
                .collect();
            (!kept.is_empty()).then(|| MultiPoint::new(kept).into())
        }
        _ if disjoint => None,
        _ if inside => Some(geometry),
        Geometry::Line(line) => lines(window, &MultiLineString::new(vec![line.into()])),
        Geometry::LineString(line) => lines(window, &MultiLineString::new(vec![line])),
        Geometry::MultiLineString(multi) => lines(window, &multi),
        Geometry::Polygon(polygon) => polygons(window.to_polygon().intersection(&polygon)),
        Geometry::MultiPolygon(multi) => polygons(window.to_polygon().intersection(&multi)),
        Geometry::Rect(rect) => polygons(window.to_polygon().intersection(&rect.to_polygon())),
        Geometry::Triangle(triangle) => {
            polygons(window.to_polygon().intersection(&triangle.to_polygon()))
        }
        Geometry::GeometryCollection(_) => None,
    }
}

fn lines(window: geo::Rect<f64>, lines: &MultiLineString<f64>) -> Option<Geometry<f64>> {
    let mut clipped = window.to_polygon().clip(lines, false);
    clipped.0.retain(|line| line.0.len() >= 2);
    match clipped.0.len() {
        0 => None,
        1 => clipped.0.pop().map(Geometry::LineString),
        _ => Some(clipped.into()),
    }
}

fn polygons(mut polygons: MultiPolygon<f64>) -> Option<Geometry<f64>> {
    match polygons.0.len() {
        0 => None,
        1 => polygons.0.pop().map(Geometry::Polygon),
        _ => Some(polygons.into()),
    }
}

#[cfg(test)]
mod tests {
    use geo::{Area, line_string, point, polygon};

    use super::*;

    const AREA: Rect = Rect {
        min: [0.0, 0.0],
        max: [10.0, 10.0],
    };

    #[test]
    fn keeps_what_is_inside_and_drops_what_is_outside() {
        let inside: Geometry<f64> = line_string![(x: 1.0, y: 1.0), (x: 2.0, y: 2.0)].into();
        assert_eq!(clip(inside.clone(), AREA), Some(inside));
        let outside: Geometry<f64> = line_string![(x: 11.0, y: 1.0), (x: 12.0, y: 2.0)].into();
        assert_eq!(clip(outside, AREA), None);
    }

    #[test]
    fn neighbours_meet_on_the_edge() {
        let square: Geometry<f64> =
            polygon![(x: 5.0, y: 2.0), (x: 15.0, y: 2.0), (x: 15.0, y: 8.0), (x: 5.0, y: 8.0)]
                .into();
        let right = Rect::new([10.0, 0.0], [20.0, 10.0]);
        let left_part = clip(square.clone(), AREA).unwrap();
        let right_part = clip(square, right).unwrap();
        assert!((left_part.unsigned_area() - 30.0).abs() < 1e-9);
        assert!((right_part.unsigned_area() - 30.0).abs() < 1e-9);
    }

    #[test]
    fn a_point_on_an_edge_is_kept_once() {
        let on_edge: Geometry<f64> = point!(x: 10.0, y: 5.0).into();
        let right = Rect::new([10.0, 0.0], [20.0, 10.0]);
        assert_eq!(clip(on_edge.clone(), AREA), None);
        assert_eq!(clip(on_edge.clone(), right), Some(on_edge));
    }
}
