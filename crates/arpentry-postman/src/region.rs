//! The region a circuit covers: one or more polygons in degrees, each with its holes.

use serde_json::Value;

/// A longitude and a latitude, in degrees.
pub type Position = [f64; 2];

/// One or more polygons, each an outer ring and the holes cut in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Region {
    /// Per polygon, its rings: the outer one first. A ring's last position is not its first
    /// repeated.
    polygons: Vec<Vec<Vec<Position>>>,
}

/// What can be wrong with a region as asked.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegionError {
    #[error("the region is not JSON: {0}")]
    Json(String),
    #[error("the region is a {0}, not a Polygon or a MultiPolygon")]
    Kind(String),
    #[error("the region's coordinates are not rings of [longitude, latitude] in degrees")]
    Coordinates,
    #[error("a ring of the region has fewer than three positions")]
    Ring,
}

impl Region {
    /// A region from `GeoJSON`: a `Polygon` or `MultiPolygon` geometry, or a `Feature` of one,
    /// in degrees. Whether a ring winds one way or the other does not matter, and whether it
    /// repeats its first position at its end neither.
    ///
    /// # Errors
    ///
    /// If the text is not such a geometry.
    pub fn from_geojson(text: &str) -> Result<Self, RegionError> {
        let value: Value =
            serde_json::from_str(text).map_err(|error| RegionError::Json(error.to_string()))?;
        Self::from_value(&value)
    }

    fn from_value(value: &Value) -> Result<Self, RegionError> {
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("nothing");
        let coordinates = value.get("coordinates");
        let polygons = match kind {
            "Feature" => {
                return Self::from_value(value.get("geometry").unwrap_or(&Value::Null));
            }
            "Polygon" => vec![polygon(coordinates)?],
            "MultiPolygon" => coordinates
                .and_then(Value::as_array)
                .ok_or(RegionError::Coordinates)?
                .iter()
                .map(|polygon_| polygon(Some(polygon_)))
                .collect::<Result<_, _>>()?,
            other => return Err(RegionError::Kind(other.to_owned())),
        };
        Ok(Region { polygons })
    }

    /// A region of one polygon without holes, around these positions in order.
    ///
    /// # Errors
    ///
    /// If there are fewer than three, or one is not a longitude and latitude in degrees.
    pub fn polygon(ring: &[Position]) -> Result<Self, RegionError> {
        Ok(Region {
            polygons: vec![vec![closed(ring.to_vec())?]],
        })
    }

    /// Whether a position lies inside: inside an outer ring and outside its holes.
    #[must_use]
    pub fn contains(&self, position: Position) -> bool {
        // A position is inside a polygon with holes where a ray from it crosses its rings
        // an odd number of times, all rings together.
        self.polygons
            .iter()
            .any(|rings| rings.iter().filter(|ring| crosses(ring, position)).count() % 2 == 1)
    }

    /// West, south, east and north, in degrees.
    #[must_use]
    pub fn bounds(&self) -> [f64; 4] {
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for &[lon, lat] in self.polygons.iter().flatten().flatten() {
            bounds = [
                bounds[0].min(lon),
                bounds[1].min(lat),
                bounds[2].max(lon),
                bounds[3].max(lat),
            ];
        }
        bounds
    }

    /// How many positions its rings hold, all together.
    #[must_use]
    pub fn positions(&self) -> usize {
        self.polygons.iter().flatten().map(Vec::len).sum()
    }
}

/// The rings of a `GeoJSON` polygon's coordinates.
fn polygon(coordinates: Option<&Value>) -> Result<Vec<Vec<Position>>, RegionError> {
    let rings = coordinates
        .and_then(Value::as_array)
        .filter(|rings| !rings.is_empty())
        .ok_or(RegionError::Coordinates)?;
    rings
        .iter()
        .map(|ring| {
            let positions = ring
                .as_array()
                .ok_or(RegionError::Coordinates)?
                .iter()
                .map(|position| match position.as_array().map(Vec::as_slice) {
                    Some([lon, lat, ..]) => match (lon.as_f64(), lat.as_f64()) {
                        (Some(lon), Some(lat)) => Ok([lon, lat]),
                        _ => Err(RegionError::Coordinates),
                    },
                    _ => Err(RegionError::Coordinates),
                })
                .collect::<Result<Vec<Position>, _>>()?;
            closed(positions)
        })
        .collect()
}

/// A ring without its first position repeated at its end, checked.
fn closed(mut ring: Vec<Position>) -> Result<Vec<Position>, RegionError> {
    let degrees =
        |&[lon, lat]: &Position| (-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat);
    if !ring.iter().all(degrees) {
        return Err(RegionError::Coordinates);
    }
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    if ring.len() < 3 {
        return Err(RegionError::Ring);
    }
    Ok(ring)
}

/// Whether a ray going east from a position crosses a ring an odd number of times.
fn crosses(ring: &[Position], [x, y]: Position) -> bool {
    let mut inside = false;
    let mut previous = ring[ring.len() - 1];
    for &current in ring {
        let ([x0, y0], [x1, y1]) = (previous, current);
        if (y0 > y) != (y1 > y) && x < x0 + (y - y0) / (y1 - y0) * (x1 - x0) {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hole_is_outside_and_its_ring_inside() {
        let region = Region::from_geojson(
            r#"{"type": "Feature", "properties": {}, "geometry": {"type": "Polygon",
                "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]],
                                [[4, 4], [6, 4], [6, 6], [4, 6], [4, 4]]]}}"#,
        )
        .unwrap();
        assert!(region.contains([2.0, 2.0]));
        assert!(!region.contains([5.0, 5.0]));
        assert!(!region.contains([12.0, 5.0]));
        let bounds = region.bounds();
        let expected = [0.0, 0.0, 10.0, 10.0];
        assert!(
            bounds
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-12)
        );
        assert_eq!(region.positions(), 8);
    }

    #[test]
    fn a_multipolygon_holds_each_of_its_polygons() {
        let region = Region::from_geojson(
            r#"{"type": "MultiPolygon", "coordinates": [
                [[[0, 0], [1, 0], [1, 1]]], [[[5, 5], [6, 5], [6, 6], [5, 6]]]]}"#,
        )
        .unwrap();
        assert!(region.contains([0.7, 0.2]));
        assert!(region.contains([5.5, 5.5]));
        assert!(!region.contains([3.0, 3.0]));
    }

    #[test]
    fn what_is_not_a_polygon_is_refused() {
        let refused = |text: &str| Region::from_geojson(text).unwrap_err();
        assert_eq!(
            refused(r#"{"type": "Point", "coordinates": [0, 0]}"#),
            RegionError::Kind("Point".into())
        );
        assert_eq!(
            refused(r#"{"type": "Polygon", "coordinates": [[[0, 0], [1, 1], [0, 0]]]}"#),
            RegionError::Ring
        );
        assert_eq!(
            refused(r#"{"type": "Polygon", "coordinates": [[[0, 0], [1, 1], [200, 0]]]}"#),
            RegionError::Coordinates
        );
        assert!(matches!(refused("{"), RegionError::Json(_)));
    }
}
