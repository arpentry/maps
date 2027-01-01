//! The reader over the fixture of huts: the files of a shapefile, found and read together.

use std::fs;
use std::path::{Path, PathBuf};

use arpentry_shapefile::{ColumnType, Crs, Error, Reader, Record, ShapeType, Value};
use geo::Point;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

/// Copies the named companions of the fixture into a directory of their own.
fn copy(directory: &Path, name: &str, extensions: &[&str]) -> PathBuf {
    for extension in extensions {
        fs::copy(
            fixture(&format!("huts.{extension}")),
            directory.join(format!("{name}.{extension}")),
        )
        .unwrap();
    }
    directory.join(format!("{name}.{}", extensions[0]))
}

fn records(reader: Reader<fs::File>) -> Vec<Record> {
    reader.map(Result::unwrap).collect()
}

#[test]
fn reads_the_columns_of_the_table() {
    let reader = Reader::open(fixture("huts.shp")).unwrap();
    let names: Vec<&str> = reader.columns().iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "altitude", "ratio", "built"]);
    let types: Vec<ColumnType> = reader.columns().iter().map(|c| c.column_type).collect();
    assert_eq!(
        types,
        [
            ColumnType::Number,
            ColumnType::Character,
            ColumnType::Number,
            ColumnType::Number,
            ColumnType::Date
        ]
    );
    assert_eq!(reader.columns()[3].decimals, 6);
}

#[test]
fn reads_the_header_and_the_sidecars() {
    let reader = Reader::open(fixture("huts.shp")).unwrap();
    assert_eq!(reader.header().shape_type, ShapeType::Point);
    let bounds = reader.header().bounds;
    assert_eq!(bounds.min().x_y(), (-120.125, -33.5));
    assert_eq!(bounds.max().x_y(), (7.5, 46.25));
    assert_eq!(reader.crs(), Some(&Crs::Geographic));
}

#[test]
fn reads_the_features() {
    let mut reader = Reader::open(fixture("huts.shp")).unwrap();
    let first = reader.next_record().unwrap().unwrap();
    assert_eq!(first.number, 1);
    assert_eq!(
        first.values,
        [
            Some(Value::Integer(1)),
            Some(Value::Text("first".to_owned())),
            Some(Value::Integer(2450)),
            Some(Value::Float(0.5)),
            Some(Value::Date(arpentry_shapefile::Date {
                year: 1963,
                month: 7,
                day: 4
            })),
        ]
    );
    assert_eq!(first.geometry, Some(Point::new(7.5, 46.25).into()));

    let second = reader.next_record().unwrap().unwrap();
    assert_eq!(second.number, 2);
    assert_eq!(second.values[2], Some(Value::Integer(-12)));
    assert_eq!(second.values[3], Some(Value::Float(1_234.015_625)));
    assert_eq!(second.geometry, Some(Point::new(-120.125, -33.5).into()));
    assert!(reader.next_record().unwrap().is_none());
}

#[test]
fn reads_a_shapefile_that_has_no_index() {
    // The .shx index is optional, and the reader goes through the records in order anyway.
    let directory = tempfile::tempdir().unwrap();
    let shapefile = copy(directory.path(), "point", &["shp", "dbf"]);
    assert_eq!(
        records(Reader::open(shapefile).unwrap()),
        records(Reader::open(fixture("huts.shp")).unwrap())
    );
}

#[test]
fn finds_the_companion_files_whatever_the_case_of_their_extension() {
    let directory = tempfile::tempdir().unwrap();
    let shapefile = directory.path().join("POINT.SHP");
    fs::copy(fixture("huts.shp"), &shapefile).unwrap();
    fs::copy(fixture("huts.dbf"), directory.path().join("POINT.DBF")).unwrap();
    assert_eq!(
        records(Reader::open(shapefile).unwrap()),
        records(Reader::open(fixture("huts.shp")).unwrap())
    );
}

#[test]
fn takes_the_charset_from_the_cpg_sidecar() {
    let directory = tempfile::tempdir().unwrap();
    let shapefile = copy(directory.path(), "point", &["shp", "dbf"]);
    let text = |shapefile: &Path| {
        Reader::open(shapefile)
            .unwrap()
            .next_record()
            .unwrap()
            .unwrap()
            .values
            .remove(1)
    };

    // The table's code page is Windows ANSI, in which the fixture's ASCII reads the same.
    assert_eq!(text(&shapefile), Some(Value::Text("first".to_owned())));

    let attributes = fs::read(fixture("huts.dbf")).unwrap();
    let mut latin = attributes.clone();
    let offset = attributes.windows(5).position(|w| w == b"first").unwrap();
    // The bytes of "é" in UTF-8, which Latin-1 reads as two characters.
    latin[offset..offset + 2].copy_from_slice("é".as_bytes());
    fs::write(directory.path().join("point.dbf"), &latin).unwrap();
    assert_eq!(text(&shapefile), Some(Value::Text("Ã©rst".to_owned())));

    fs::write(directory.path().join("point.cpg"), "UTF-8\n").unwrap();
    assert_eq!(text(&shapefile), Some(Value::Text("érst".to_owned())));
}

#[test]
fn fails_on_a_missing_table() {
    let directory = tempfile::tempdir().unwrap();
    let shapefile = copy(directory.path(), "point", &["shp"]);
    let error = Reader::open(&shapefile).unwrap_err();
    let Error::Open { path, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(path, directory.path().join("point.dbf"));
}

#[test]
fn fails_on_a_file_that_is_not_a_shapefile() {
    let directory = tempfile::tempdir().unwrap();
    let shapefile = directory.path().join("broken.shp");
    fs::write(&shapefile, [0u8; 200]).unwrap();
    fs::copy(fixture("huts.dbf"), directory.path().join("broken.dbf")).unwrap();
    assert!(matches!(
        Reader::open(&shapefile).unwrap_err(),
        Error::NotAShapefile
    ));
}
