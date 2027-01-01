//! Importing a shapefile.

use std::path::Path;

use arpentry_collection::{Tags, Value};
use arpentry_io::ReadAt;
use arpentry_shapefile::{Crs, Reader};

use crate::table::{FROM_DEGREES, FROM_METRES, Row, import_rows};
use crate::{ImportError, ImportSummary};

/// Reads the features of a shapefile into the collection `name` in `data`.
///
/// A feature is stored under the number its record has in the file, and the attributes of
/// its record become its tags, under the names of their columns; a blank attribute becomes
/// no tag. The geometries are projected from the coordinate system the reader knows, which
/// is what the `.prj` sidecar declares when it was opened from a path: degrees are turned
/// into Web Mercator metres, and metres in Web Mercator are stored as they are. A polygon
/// is made valid on the grid it is stored on, as every stored area is.
///
/// # Errors
///
/// [`ImportError::UnknownCrs`] when the reader does not know its coordinate system, and
/// [`ImportError::UnsupportedCrs`] when it is neither geographic nor Web Mercator;
/// [`ImportError::Shapefile`] for a file that cannot be read; [`ImportError::Collection`]
/// if the collection cannot be written, which includes two records with the same number.
pub fn import_shapefile<S: ReadAt>(
    reader: Reader<S>,
    name: &str,
    data: &Path,
) -> Result<ImportSummary, ImportError> {
    let projection = match reader.crs() {
        Some(Crs::WebMercator) => FROM_METRES,
        Some(Crs::Geographic) => FROM_DEGREES,
        Some(Crs::Other(wkt)) => return Err(ImportError::UnsupportedCrs(wkt.clone())),
        Some(_) | None => return Err(ImportError::UnknownCrs),
    };
    let columns: Vec<String> = reader.columns().iter().map(|c| c.name.clone()).collect();
    let rows = reader.map(|record| {
        let record = record?;
        let tags: Tags = columns
            .iter()
            .zip(record.values)
            .filter_map(|(column, value)| value.map(|value| (column.clone(), tag(value))))
            .collect();
        Ok(Row {
            id: u64::from(record.number),
            geometry: record.geometry,
            tags,
        })
    });
    import_rows(rows, projection, name, data)
}

/// The value of an attribute as a tag carries it: the scalars a tile can hold, and a date
/// as its ISO 8601 text.
fn tag(value: arpentry_shapefile::Value) -> Value {
    use arpentry_shapefile::Value as Attribute;
    match value {
        Attribute::Text(text) => Value::String(text),
        Attribute::Integer(number) => Value::Integer(number),
        Attribute::Float(number) => Value::Float(number),
        Attribute::Bool(flag) => Value::Bool(flag),
        Attribute::Date(date) => Value::String(date.to_string()),
        Attribute::DateTime(at) => Value::String(at.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use arpentry_collection::{Collection, ValueRef, mercator};
    use arpentry_shapefile::Charset;
    use geo::{Area, Geometry};

    use super::*;

    const HEADER: usize = 100;

    /// A `.shp` file of the given records.
    fn shp(shape_type: i32, records: &[Vec<u8>]) -> Vec<u8> {
        let mut buffer = vec![0u8; HEADER];
        buffer[0..4].copy_from_slice(&9994i32.to_be_bytes());
        buffer[32..36].copy_from_slice(&shape_type.to_le_bytes());
        for (index, record) in records.iter().enumerate() {
            buffer.extend_from_slice(&i32::try_from(index + 1).unwrap().to_be_bytes());
            buffer.extend_from_slice(&i32::try_from(record.len() / 2).unwrap().to_be_bytes());
            buffer.extend_from_slice(record);
        }
        let words = i32::try_from(buffer.len() / 2).unwrap();
        buffer[24..28].copy_from_slice(&words.to_be_bytes());
        buffer
    }

    /// A polygon record of one clockwise ring.
    fn square(min: f64, max: f64) -> Vec<u8> {
        let ring = [[min, min], [min, max], [max, max], [max, min], [min, min]];
        let mut record = 5i32.to_le_bytes().to_vec();
        record.extend_from_slice(&[0u8; 32]);
        record.extend_from_slice(&1i32.to_le_bytes());
        record.extend_from_slice(&5i32.to_le_bytes());
        record.extend_from_slice(&0i32.to_le_bytes());
        for [x, y] in ring {
            record.extend_from_slice(&x.to_le_bytes());
            record.extend_from_slice(&y.to_le_bytes());
        }
        record
    }

    /// A `.dbf` table of one character column, `name`, five bytes wide.
    fn dbf(names: &[&str]) -> Vec<u8> {
        let mut buffer = vec![0u8; 65];
        buffer[0] = 0x03;
        buffer[4..8].copy_from_slice(&u32::try_from(names.len()).unwrap().to_le_bytes());
        buffer[8..10].copy_from_slice(&65u16.to_le_bytes());
        buffer[10..12].copy_from_slice(&6u16.to_le_bytes());
        buffer[32..36].copy_from_slice(b"name");
        buffer[43] = b'C';
        buffer[48] = 5;
        buffer[64] = 0x0D;
        for name in names {
            buffer.push(b' ');
            let mut field = name.as_bytes().to_vec();
            field.resize(5, b' ');
            buffer.extend_from_slice(&field);
        }
        buffer
    }

    #[test]
    fn imports_polygons_in_metres_as_they_are() {
        let data = tempfile::tempdir().unwrap();
        let reader = Reader::new(
            shp(5, &[square(0.0, 1000.0), square(5000.0, 5010.0)]),
            dbf(&["a", ""]),
        )
        .unwrap()
        .with_charset(Charset::Utf8)
        .with_crs(Crs::WebMercator);
        let summary = import_shapefile(reader, "squares", data.path()).unwrap();
        assert_eq!(summary.collections, [("squares".to_owned(), 2)]);

        let squares = Collection::open(&data.path().join("squares")).unwrap();
        let first = squares.get(1).unwrap();
        assert_eq!(first.get("name"), Some(ValueRef::String("a")));
        let Geometry::Polygon(polygon) = first.geometry() else {
            panic!("a polygon")
        };
        // Snapped to a centimetre grid, so the sides move by up to half of one.
        assert!((polygon.unsigned_area() - 1_000_000.0).abs() < 50.0);
        let second = squares.get(2).unwrap();
        assert!(second.get("name").is_none(), "a blank attribute is no tag");
    }

    #[test]
    fn projects_degrees_into_metres() {
        let data = tempfile::tempdir().unwrap();
        let reader = Reader::new(shp(5, &[square(0.0, 1.0)]), dbf(&["a"]))
            .unwrap()
            .with_crs(Crs::Geographic);
        import_shapefile(reader, "degrees", data.path()).unwrap();
        let degrees = Collection::open(&data.path().join("degrees")).unwrap();
        let envelope = degrees.get(1).unwrap().envelope();
        let [east, north] = mercator::from_degrees(1.0, 1.0);
        assert!((envelope.max[0] - east).abs() < 0.01 && (envelope.max[1] - north).abs() < 0.01);
    }

    #[test]
    fn refuses_a_coordinate_system_it_cannot_project() {
        let data = tempfile::tempdir().unwrap();
        let unknown = Reader::new(shp(5, &[square(0.0, 1.0)]), dbf(&["a"])).unwrap();
        assert!(matches!(
            import_shapefile(unknown, "x", data.path()).unwrap_err(),
            ImportError::UnknownCrs
        ));
        let other = Reader::new(shp(5, &[square(0.0, 1.0)]), dbf(&["a"]))
            .unwrap()
            .with_crs(Crs::parse("PROJCS[\"CH1903+ / LV95\"]"));
        assert!(matches!(
            import_shapefile(other, "x", data.path()).unwrap_err(),
            ImportError::UnsupportedCrs(_)
        ));
        assert!(!data.path().join("x").exists());
    }

    #[test]
    fn leaves_out_a_record_without_a_geometry() {
        let data = tempfile::tempdir().unwrap();
        let null = 0i32.to_le_bytes().to_vec();
        let reader = Reader::new(shp(5, &[null, square(0.0, 1.0)]), dbf(&["a", "b"]))
            .unwrap()
            .with_crs(Crs::WebMercator);
        let summary = import_shapefile(reader, "some", data.path()).unwrap();
        assert_eq!(summary.collections, [("some".to_owned(), 1)]);
        assert_eq!(summary.skipped["records without a geometry"], 1);
        let some = Collection::open(&data.path().join("some")).unwrap();
        assert!(some.get(2).is_some(), "stored under its record number");
    }
}
