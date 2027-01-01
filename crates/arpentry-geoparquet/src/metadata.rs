//! The `geo` metadata, which makes a Parquet file a GeoParquet file.
//!
//! - GeoParquet 1.1: <https://geoparquet.org/releases/v1.1.0/>

use serde_json::Value as Json;

use crate::{Crs, Error, Result};

/// What the metadata says of the primary geometry column.
#[derive(Debug, PartialEq)]
pub(crate) struct Geo {
    /// The name of the column.
    pub(crate) column: String,
    /// Its coordinate system, `None` where the metadata declares it unknown.
    pub(crate) crs: Option<Crs>,
}

/// Reads the `geo` metadata of a file.
///
/// # Errors
///
/// [`Error::Metadata`] when it is not JSON or does not describe its primary column, and
/// [`Error::UnsupportedEncoding`] when that column is not well-known binary.
pub(crate) fn parse(text: &str) -> Result<Geo> {
    let malformed = |detail: &str| Error::Metadata(detail.to_owned());
    let json: Json = serde_json::from_str(text).map_err(|e| Error::Metadata(e.to_string()))?;
    let column = json
        .get("primary_column")
        .and_then(Json::as_str)
        .ok_or_else(|| malformed("it names no primary column"))?;
    let described = json
        .get("columns")
        .and_then(|columns| columns.get(column))
        .ok_or_else(|| malformed("it does not describe its primary column"))?;
    let encoding = described
        .get("encoding")
        .and_then(Json::as_str)
        .ok_or_else(|| malformed("it gives its primary column no encoding"))?;
    if !encoding.eq_ignore_ascii_case("WKB") {
        return Err(Error::UnsupportedEncoding(encoding.to_owned()));
    }
    // The specification: a column without `crs` is in longitude and latitude on WGS 84
    // (OGC:CRS84), and one whose `crs` is null is in a system no one recorded.
    let crs = match described.get("crs") {
        None => Some(Crs::Geographic),
        Some(Json::Null) => None,
        Some(crs) => Some(declared(crs)),
    };
    Ok(Geo {
        column: column.to_owned(),
        crs,
    })
}

/// The coordinate system of a `crs` member: PROJJSON, as the specification has it, or the
/// `AUTHORITY:CODE` string some writers put in its place. As with a shapefile's, the datum
/// of a geographic system is not read.
fn declared(crs: &Json) -> Crs {
    if let Json::String(name) = crs {
        let (authority, code) = name.split_once(':').unwrap_or((name, ""));
        return named(authority, code).unwrap_or_else(|| Crs::Other(name.clone()));
    }
    if crs.get("type").and_then(Json::as_str) == Some("GeographicCRS") {
        return Crs::Geographic;
    }
    let id = crs.get("id");
    let authority = id
        .and_then(|id| id.get("authority"))
        .and_then(Json::as_str)
        .unwrap_or_default();
    let code = match id.and_then(|id| id.get("code")) {
        Some(Json::String(code)) => code.clone(),
        Some(code) => code.to_string(),
        None => String::new(),
    };
    named(authority, &code).unwrap_or_else(|| Crs::Other(crs.to_string()))
}

/// The system an authority's code names, when it is one the reader recognizes.
fn named(authority: &str, code: &str) -> Option<Crs> {
    match (authority.to_ascii_uppercase().as_str(), code) {
        ("OGC", "CRS84") | ("EPSG", "4326") => Some(Crs::Geographic),
        ("EPSG", "3857" | "900913") => Some(Crs::WebMercator),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_duckdb_writes() {
        let geo = r#"{"version":"1.0.0","primary_column":"geometry","columns":{"geometry":{"encoding":"WKB","geometry_types":["Polygon","MultiPolygon"],"bbox":[0.0,0.0,5.0,5.0]}}}"#;
        assert_eq!(
            parse(geo).unwrap(),
            Geo {
                column: "geometry".into(),
                crs: Some(Crs::Geographic)
            }
        );
    }

    #[test]
    fn reads_the_coordinate_system_it_declares() {
        let with = |crs: &str| {
            let geo = format!(
                r#"{{"primary_column":"geom","columns":{{"geom":{{"encoding":"WKB","crs":{crs}}}}}}}"#
            );
            parse(&geo).unwrap().crs
        };
        assert_eq!(with("null"), None);
        assert_eq!(
            with(r#"{"type":"GeographicCRS","name":"WGS 84"}"#),
            Some(Crs::Geographic)
        );
        assert_eq!(
            with(r#"{"type":"ProjectedCRS","id":{"authority":"EPSG","code":3857}}"#),
            Some(Crs::WebMercator)
        );
        assert_eq!(with(r#""EPSG:3857""#), Some(Crs::WebMercator));
        assert_eq!(with(r#""OGC:CRS84""#), Some(Crs::Geographic));
        assert!(matches!(
            with(r#"{"type":"ProjectedCRS","id":{"authority":"EPSG","code":2056}}"#),
            Some(Crs::Other(_))
        ));
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        assert!(matches!(parse("{"), Err(Error::Metadata(_))));
        assert!(matches!(
            parse(r#"{"primary_column":"geom","columns":{}}"#),
            Err(Error::Metadata(_))
        ));
        assert!(matches!(
            parse(r#"{"primary_column":"geom","columns":{"geom":{"encoding":"polygon"}}}"#),
            Err(Error::UnsupportedEncoding(encoding)) if encoding == "polygon"
        ));
    }
}
