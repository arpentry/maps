//! A graph read from the fixture under `tests/data`, which `generate.sql` writes with
//! DuckDB in the columns of Overture's segments.

// DuckDB is a name, not an item to put in backticks.
#![allow(clippy::doc_markdown)]

use std::path::PathBuf;

use arpentry_routing::graph::{CLOSED, Edge};
use arpentry_routing::{Class, Error, Point, Profile, overture};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

#[test]
fn reads_a_graph_out_of_overtures_segments() {
    let graph = overture::import(&[fixture("segments.parquet")], None).unwrap();
    // The five connectors, in the order of their identifiers; the street is cut at the
    // second, where the footway crosses it and where it becomes one-way. The road under
    // construction and the railway are no edges.
    assert_eq!(graph.vertices(), 5);
    assert_eq!(graph.point(1), Point::from_degrees(7.001, 46.0));
    let edge = |tail, head| Edge { tail, head };
    assert_eq!(
        graph.edges(),
        [edge(0, 1), edge(1, 2), edge(3, 1), edge(1, 4)]
    );
    assert_eq!(
        [0, 1, 2, 3].map(|edge| graph.class(edge)),
        [Class::Local, Class::Local, Class::Path, Class::Path]
    );

    // 77 m at nine tenths of the limit of 50 km/h, and back; then forward alone.
    let street = graph.weights(0, Profile::Car);
    assert_eq!(street.forward, street.backward);
    assert!((6000..6300).contains(&street.forward), "{street:?}");
    let oneway = graph.weights(1, Profile::Car);
    assert_eq!((oneway.forward, oneway.backward), (street.forward, CLOSED));
    // No car on the footway, and a walker on all of it.
    for footway in [2, 3] {
        let car = graph.weights(footway, Profile::Car);
        assert_eq!((car.forward, car.backward), (CLOSED, CLOSED));
        assert_ne!(graph.weights(footway, Profile::Foot).forward, CLOSED);
    }
    assert_eq!(graph.networks(Profile::Foot), 1);
}

#[test]
fn refuses_a_file_that_is_not_of_segments() {
    let other = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../arpentry-geoparquet/tests/data/features.parquet");
    let error = overture::import(std::slice::from_ref(&other), None).unwrap_err();
    assert!(matches!(error, Error::NotSegments(path) if path == other));
    let missing = fixture("missing.parquet");
    let error = overture::import(&[missing], None).unwrap_err();
    assert!(matches!(error, Error::Overture { .. }));
}
