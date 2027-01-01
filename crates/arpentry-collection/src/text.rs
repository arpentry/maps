//! The text form of a collection: GeoJSON features, one per line, in degrees.
//!
//! The text form is for three things: small inputs no binary reader handles yet, looking at
//! what a collection holds, and tests. It is never used between the stages of the
//! pipeline, and never for bulk data -- every coordinate written as decimal text and parsed
//! back takes several times the space and far more time than the binary records.
//!
//! Each line is a GeoJSON `Feature` with two members beside the standard ones: `id`, the
//! identifier the feature is stored under, and `zooms`, its zoom range as `[min, end)`,
//! left out when it is every zoom. Coordinates are written in full, so that importing what
//! was written gives back the same features, bit for bit on the grid.

use std::io::{self, Write};

use geo::{Coord, Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon};
use serde_json::Value as Json;

use crate::FeatureRef;
use crate::feature::{Feature, Tags, Value, ValueRef, Zooms};
use crate::mercator;

/// Writes a feature as one line of the text form, newline included.
///
/// # Errors
///
/// Fails if `out` does.
pub fn write(feature: &FeatureRef<'_>, out: &mut impl Write) -> io::Result<()> {
    write!(out, r#"{{"type":"Feature","id":{}"#, feature.id())?;
    let zooms = feature.zooms();
    if zooms != Zooms::ALL {
        write!(out, r#","zooms":[{},{}]"#, zooms.min(), zooms.end())?;
    }
    out.write_all(br#","properties":{"#)?;
    for (index, (key, value)) in feature.tags().enumerate() {
        if index > 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut *out, key)?;
        out.write_all(b":")?;
        match value {
            ValueRef::String(string) => serde_json::to_writer(&mut *out, string)?,
            ValueRef::Integer(integer) => write!(out, "{integer}")?,
            // Written by serde so that a whole float keeps its decimal point and reads back
            // as a float; one that is not finite has no JSON spelling and is written null.
            ValueRef::Float(float) => serde_json::to_writer(&mut *out, &float)?,
            ValueRef::Bool(boolean) => write!(out, "{boolean}")?,
        }
    }
    out.write_all(br#"},"geometry":"#)?;
    write_geometry(&feature.geometry(), out)?;
    out.write_all(b"}\n")
}

fn write_geometry(geometry: &Geometry<f64>, out: &mut impl Write) -> io::Result<()> {
    let kind = match geometry {
        Geometry::Point(_) => "Point",
        Geometry::LineString(_) => "LineString",
        Geometry::Polygon(_) => "Polygon",
        Geometry::MultiPoint(_) => "MultiPoint",
        Geometry::MultiLineString(_) => "MultiLineString",
        Geometry::MultiPolygon(_) => "MultiPolygon",
        // A stored feature is never anything else.
        _ => return out.write_all(b"null"),
    };
    write!(out, r#"{{"type":"{kind}","coordinates":"#)?;
    match geometry {
        Geometry::Point(point) => position(point.0, out)?,
        Geometry::LineString(line) => positions(line, out)?,
        Geometry::Polygon(polygon) => rings(polygon, out)?,
        Geometry::MultiPoint(points) => list(&points.0, out, |point, out| position(point.0, out))?,
        Geometry::MultiLineString(lines) => list(&lines.0, out, |line, out| positions(line, out))?,
        Geometry::MultiPolygon(polygons) => {
            list(&polygons.0, out, |polygon, out| rings(polygon, out))?;
        }
        _ => {}
    }
    out.write_all(b"}")
}

fn list<T>(
    items: &[T],
    out: &mut dyn Write,
    item: impl Fn(&T, &mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    out.write_all(b"[")?;
    for (index, value) in items.iter().enumerate() {
        if index > 0 {
            out.write_all(b",")?;
        }
        item(value, out)?;
    }
    out.write_all(b"]")
}

fn rings(polygon: &Polygon<f64>, out: &mut dyn Write) -> io::Result<()> {
    let rings: Vec<&LineString<f64>> = std::iter::once(polygon.exterior())
        .chain(polygon.interiors())
        .collect();
    list(&rings, out, |ring, out| positions(ring, out))
}

fn positions(line: &LineString<f64>, out: &mut dyn Write) -> io::Result<()> {
    list(&line.0, out, |coord, out| position(*coord, out))
}

/// A position in degrees, written with as many digits as it takes to read back the same
/// number, which is what Rust's formatting of a float does.
fn position(coord: Coord<f64>, out: &mut dyn Write) -> io::Result<()> {
    let [lon, lat] = mercator::to_degrees(coord.x, coord.y);
    write!(out, "[{lon},{lat}]")
}

/// A line of the text form, read.
#[derive(Clone, PartialEq, Debug)]
pub struct Parsed {
    /// The `id` of the line, when it is a non-negative integer.
    pub id: Option<u64>,
    pub feature: Feature,
    /// The properties that were not scalars -- objects, arrays and nulls -- and so were
    /// left out of the tags.
    pub dropped: usize,
}

/// Why a line is not a feature of the text form.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TextError {
    #[error("not json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not a feature: {0}")]
    NotAFeature(String),
}

/// Reads one line of the text form.
///
/// # Errors
///
/// [`TextError::Json`] if the line is not JSON, and [`TextError::NotAFeature`] if it is
/// not a GeoJSON feature with a geometry, or its `zooms` are not a range.
pub fn parse(line: &str) -> Result<Parsed, TextError> {
    let json: Json = serde_json::from_str(line)?;
    let not = |what: &str| TextError::NotAFeature(what.to_owned());
    if json.get("type").and_then(Json::as_str) != Some("Feature") {
        return Err(not("its type is not \"Feature\""));
    }
    let geometry = json
        .get("geometry")
        .filter(|geometry| !geometry.is_null())
        .ok_or_else(|| not("it has no geometry"))
        .and_then(|geometry| {
            read_geometry(geometry).ok_or_else(|| not("its geometry is not one"))
        })?;

    let zooms = match json.get("zooms") {
        None | Some(Json::Null) => Zooms::ALL,
        Some(zooms) => zooms
            .as_array()
            .filter(|range| range.len() == 2)
            .and_then(|range| {
                let bound =
                    |value: &Json| value.as_u64().and_then(|value| u8::try_from(value).ok());
                Zooms::new(bound(&range[0])?, bound(&range[1])?)
            })
            .ok_or_else(|| not("its zooms are not a range [min, end)"))?,
    };

    let mut tags = Tags::new();
    let mut dropped = 0;
    if let Some(properties) = json.get("properties").and_then(Json::as_object) {
        for (key, value) in properties {
            let value = match value {
                Json::String(string) => Value::String(string.clone()),
                Json::Bool(boolean) => Value::Bool(*boolean),
                Json::Number(number) => match number.as_i64() {
                    Some(integer) => Value::Integer(integer),
                    None => Value::Float(number.as_f64().unwrap_or(f64::NAN)),
                },
                Json::Null | Json::Array(_) | Json::Object(_) => {
                    dropped += 1;
                    continue;
                }
            };
            tags.insert(key.clone(), value);
        }
    }

    Ok(Parsed {
        id: json.get("id").and_then(Json::as_u64),
        feature: Feature {
            zooms,
            tags,
            geometry,
        },
        dropped,
    })
}

fn read_geometry(json: &Json) -> Option<Geometry<f64>> {
    let coordinates = json.get("coordinates")?;
    Some(match json.get("type")?.as_str()? {
        "Point" => Point::from(read_position(coordinates)?).into(),
        "LineString" => read_line(coordinates)?.into(),
        "Polygon" => read_polygon(coordinates)?.into(),
        "MultiPoint" => MultiPoint::new(
            each(coordinates, read_position)?
                .into_iter()
                .map(Point::from)
                .collect(),
        )
        .into(),
        "MultiLineString" => MultiLineString::new(each(coordinates, read_line)?).into(),
        "MultiPolygon" => MultiPolygon::new(each(coordinates, read_polygon)?).into(),
        _ => return None,
    })
}

fn each<T>(json: &Json, read: impl Fn(&Json) -> Option<T>) -> Option<Vec<T>> {
    json.as_array()?.iter().map(read).collect()
}

fn read_position(json: &Json) -> Option<Coord<f64>> {
    let position = json.as_array()?;
    let (lon, lat) = (position.first()?.as_f64()?, position.get(1)?.as_f64()?);
    let [x, y] = mercator::from_degrees(lon, lat);
    Some(Coord { x, y })
}

fn read_line(json: &Json) -> Option<LineString<f64>> {
    Some(LineString::new(each(json, read_position)?))
}

fn read_polygon(json: &Json) -> Option<Polygon<f64>> {
    let mut rings = each(json, read_line)?.into_iter();
    Some(Polygon::new(rings.next()?, rings.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_feature() {
        let parsed = parse(
            r#"{"type":"Feature","id":42,"zooms":[9,10],
                "properties":{"name":"Lac","depth":310,"area":580.1,"deep":true,"x":null,"y":{"z":1}},
                "geometry":{"type":"Point","coordinates":[6.6,46.5]}}"#,
        )
        .unwrap();
        assert_eq!(parsed.id, Some(42));
        assert_eq!(parsed.feature.zooms, Zooms::new(9, 10).unwrap());
        assert_eq!(parsed.feature.get("depth"), Some(&Value::Integer(310)));
        assert_eq!(parsed.feature.get("area"), Some(&Value::Float(580.1)));
        assert_eq!(parsed.dropped, 2);
    }

    #[test]
    fn an_identifier_that_is_not_a_non_negative_integer_is_none() {
        for id in [r#""a""#, "-1", "1.5"] {
            let line = format!(
                r#"{{"type":"Feature","id":{id},"properties":{{}},"geometry":{{"type":"Point","coordinates":[0,0]}}}}"#
            );
            assert_eq!(parse(&line).unwrap().id, None, "{id}");
        }
    }

    #[test]
    fn refuses_what_is_not_a_feature() {
        assert!(parse("not json").is_err());
        assert!(parse(r#"{"type":"FeatureCollection"}"#).is_err());
        assert!(parse(r#"{"type":"Feature","geometry":null}"#).is_err());
        assert!(
            parse(r#"{"type":"Feature","zooms":[3,1],"geometry":{"type":"Point","coordinates":[0,0]}}"#)
                .is_err()
        );
    }
}
