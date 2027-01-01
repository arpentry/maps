//! Reading the fixtures under `tests/data`, which `generate.sql` writes with DuckDB.

// DuckDB is a name, not an item to put in backticks.
#![allow(clippy::doc_markdown)]

use std::path::PathBuf;

use arpentry_geoparquet::{Columns, Crs, Error, Reader, Record, Value};
use geo::{Geometry, MultiPolygon, polygon};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

fn records(reader: Reader) -> Vec<Record> {
    reader.collect::<Result<_, _>>().expect("records")
}

#[test]
fn reads_the_scalar_columns_and_the_geometry() {
    let reader = Reader::open(fixture("features.parquet")).unwrap();
    // The struct, the list and the date are not read.
    assert_eq!(reader.columns(), ["rank", "subtype", "share", "checked"]);
    assert_eq!(reader.crs(), Some(&Crs::Geographic));

    let records = records(reader);
    assert_eq!(records.len(), 4);
    let numbers: Vec<u64> = records.iter().map(|record| record.number).collect();
    assert_eq!(numbers, [0, 1, 2, 3]);

    assert_eq!(
        records[0].values,
        [
            Some(Value::Integer(1)),
            Some(Value::Text("forest".into())),
            Some(Value::Float(0.5)),
            Some(Value::Bool(true)),
        ]
    );
    assert_eq!(
        records[0].geometry,
        Some(Geometry::Polygon(
            polygon![(x: 0.0, y: 0.0), (x: 1.0, y: 0.0), (x: 1.0, y: 1.0), (x: 0.0, y: 1.0)]
        ))
    );

    let Some(Geometry::MultiPolygon(MultiPolygon(parts))) = &records[1].geometry else {
        panic!("a multipolygon")
    };
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[1].interiors().len(), 1, "the hole is kept");

    assert_eq!(records[2].values[0], Some(Value::Integer(3)));
    assert!(
        records[2].values[1..].iter().all(Option::is_none),
        "null cells are no values"
    );
    assert!(records[3].geometry.is_none(), "a null geometry is none");
}

#[test]
fn reads_snappy_as_it_reads_zstd() {
    let zstd = records(Reader::open(fixture("features.parquet")).unwrap());
    let snappy = records(Reader::open(fixture("features_snappy.parquet")).unwrap());
    assert_eq!(zstd, snappy);
}

#[test]
fn reads_from_any_positioned_source() {
    let bytes = std::fs::read(fixture("features.parquet")).unwrap();
    let from_bytes = records(Reader::new(bytes).unwrap());
    let from_file = records(Reader::open(fixture("features.parquet")).unwrap());
    assert_eq!(from_bytes, from_file);
}

#[test]
fn refuses_parquet_without_geo_metadata() {
    assert!(matches!(
        Reader::open(fixture("plain.parquet")),
        Err(Error::NotGeoParquet)
    ));
}

#[test]
fn refuses_what_is_not_parquet() {
    assert!(matches!(
        Reader::new(b"not a parquet file".to_vec()),
        Err(Error::Parquet(_))
    ));
    assert!(matches!(
        Reader::open(fixture("missing.parquet")),
        Err(Error::Open { .. })
    ));
}

#[test]
fn reads_the_columns_it_is_named_whatever_they_nest() {
    let columns = Columns::Named(vec![
        "flags".to_owned(),
        "names".to_owned(),
        "source_tags".to_owned(),
        "absent".to_owned(),
    ]);
    let reader = Reader::open_with(fixture("nested.parquet"), &columns).unwrap();
    // In the table's order, and without the name it has no column for.
    assert_eq!(reader.columns(), ["names", "source_tags", "flags"]);

    let records = records(reader);
    let text = |text: &str| Value::Text(text.to_owned());
    let [names, tags, flags] = records[0].values.as_slice() else {
        panic!("three columns");
    };
    let names = names.as_ref().unwrap();
    assert_eq!(names.field("primary"), Some(&text("Rhône")));
    assert_eq!(
        names.field("common"),
        Some(&Value::Map(vec![
            (text("de"), Some(text("Rhone"))),
            (text("it"), Some(text("Rodano"))),
        ]))
    );
    assert_eq!(
        tags,
        &Some(Value::Map(vec![(text("waterway"), Some(text("river")))]))
    );
    let flag = flags.as_ref().unwrap().elements().next().unwrap();
    assert_eq!(
        flag.field("values").unwrap().elements().collect::<Vec<_>>(),
        [&text("is_bridge")]
    );
    assert_eq!(flag.field("between").unwrap().elements().count(), 2);

    assert_eq!(records[1].values, [None, None, None]);
    assert!(records[1].geometry.is_some());
}

#[test]
fn the_row_groups_read_apart_give_the_records_of_the_file() {
    let whole = records(Reader::open(fixture("features.parquet")).unwrap());
    let groups = Reader::open(fixture("features.parquet"))
        .unwrap()
        .row_groups();
    assert!(!groups.is_empty());
    let apart: Vec<Record> = groups.into_iter().flat_map(records).collect();
    assert_eq!(apart, whole);

    let mut begun = Reader::open(fixture("features.parquet")).unwrap();
    begun.next_record().unwrap();
    assert!(begun.row_groups().is_empty(), "nothing left to give");
}
