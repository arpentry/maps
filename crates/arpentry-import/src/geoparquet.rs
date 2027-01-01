//! Importing a GeoParquet file.

use std::path::Path;

use arpentry_collection::{Tags, Value};
use arpentry_geoparquet::{Crs, Reader};

use crate::table::{FROM_DEGREES, FROM_METRES, Row, import_rows};
use crate::{ImportError, ImportSummary};

/// Reads the features of a GeoParquet file into the collection `name` in `data`.
///
/// A feature is stored under its row's position in the file, counted from zero, and the
/// scalar cells of its row become its tags, under the names of their columns; a null cell
/// becomes no tag, and a column the reader leaves unread, a struct or a list, none either.
/// The geometries are projected from the coordinate system the file's `geo` metadata
/// declares, which is longitude and latitude when it declares none: degrees are turned
/// into Web Mercator metres, and metres in Web Mercator are stored as they are. A polygon
/// is made valid on the grid it is stored on, as every stored area is.
///
/// # Errors
///
/// [`ImportError::UnknownCrs`] when the metadata says the coordinate system is unknown,
/// and [`ImportError::UnsupportedCrs`] when it is neither geographic nor Web Mercator;
/// [`ImportError::GeoParquet`] for a file that cannot be read; [`ImportError::Collection`]
/// if the collection cannot be written.
pub fn import_geoparquet(
    reader: Reader,
    name: &str,
    data: &Path,
) -> Result<ImportSummary, ImportError> {
    let projection = match reader.crs() {
        Some(Crs::WebMercator) => FROM_METRES,
        Some(Crs::Geographic) => FROM_DEGREES,
        Some(Crs::Other(crs)) => return Err(ImportError::UnsupportedCrs(crs.clone())),
        Some(_) | None => return Err(ImportError::UnknownCrs),
    };
    let columns = reader.columns().to_vec();
    let rows = reader.map(|record| {
        let record = record?;
        let tags: Tags = columns
            .iter()
            .zip(record.values)
            .filter_map(|(column, value)| Some((column.clone(), tag(value?)?)))
            .collect();
        Ok(Row {
            id: record.number,
            geometry: record.geometry,
            tags,
        })
    });
    import_rows(rows, projection, name, data)
}

/// The value of a cell as a tag carries it, `None` for one that nests others, which a
/// column of scalars does not hold.
fn tag(value: arpentry_geoparquet::Value) -> Option<Value> {
    use arpentry_geoparquet::Value as Cell;
    Some(match value {
        Cell::Text(text) => Value::String(text),
        Cell::Integer(number) => Value::Integer(number),
        Cell::Float(number) => Value::Float(number),
        Cell::Bool(flag) => Value::Bool(flag),
        Cell::List(_) | Cell::Group(_) | Cell::Map(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use arpentry_collection::{Collection, ValueRef, mercator};
    use geo::{Area, Geometry};

    use super::*;

    /// The fixtures of the reader, which DuckDB writes as `scripts/planet/run.sh` does.
    fn fixture(name: &str) -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../arpentry-geoparquet/tests/data")
            .join(name)
    }

    #[test]
    fn imports_rows_in_degrees_as_areas_in_metres() {
        let data = tempfile::tempdir().unwrap();
        let reader = Reader::open(fixture("features.parquet")).unwrap();
        let summary = import_geoparquet(reader, "features", data.path()).unwrap();
        assert_eq!(summary.collections, [("features".to_owned(), 3)]);
        assert_eq!(summary.skipped["records without a geometry"], 1);

        let features = Collection::open(&data.path().join("features")).unwrap();
        let forest = features.get(0).unwrap();
        assert_eq!(forest.get("subtype"), Some(ValueRef::String("forest")));
        assert_eq!(forest.get("rank"), Some(ValueRef::Integer(1)));
        assert_eq!(forest.get("checked"), Some(ValueRef::Bool(true)));
        assert!(forest.get("cartography").is_none(), "a struct is no tag");
        let Geometry::Polygon(polygon) = forest.geometry() else {
            panic!("a polygon")
        };
        let [east, north] = mercator::from_degrees(1.0, 1.0);
        let expected = east * north;
        assert!((polygon.unsigned_area() - expected).abs() / expected < 1e-6);

        let snow = features.get(1).unwrap();
        assert!(matches!(snow.geometry(), Geometry::MultiPolygon(_)));
        let unnamed = features.get(2).unwrap();
        assert!(unnamed.get("subtype").is_none(), "a null cell is no tag");
        assert!(
            features.get(3).is_none(),
            "the row without a geometry is left out"
        );
    }
}
