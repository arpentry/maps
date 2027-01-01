//! The zoom a city is first named at, from the room the cells of the screen have for it, in a
//! small import derived as the planet is: a crowded cell, a city alone in a smaller cell
//! within it, cities alone in cells of their own, and the places that are not cities.

mod common;

use arpentry_collection::mercator::WORLD;
use arpentry_collection::{Collection, Feature, Value};
use arpentry_pipeline::tile::pixel;
use arpentry_pipeline::{DeriveOptions, derive};
use geo::Point;

use common::{rest, write};

/// The side of a cell at a zoom, in metres: a quarter of a tile's.
fn side(zoom: u8) -> f64 {
    128.0 * pixel(zoom)
}

/// The south-west corner of a cell at zoom 2, which is a corner of a cell at every zoom after:
/// what lies within a cell of zoom 7 from it lies in one cell at every zoom.
fn corner(column: f64, row: f64) -> [f64; 2] {
    [
        -WORLD / 2.0 + column * side(2),
        -WORLD / 2.0 + row * side(2),
    ]
}

/// A settlement, `at` kilometres north-east of a corner.
fn place(kind: &str, population: &str, corner: [f64; 2], at: [f64; 2]) -> Feature {
    let point = Point::new(corner[0] + at[0] * 1e3, corner[1] + at[1] * 1e3);
    Feature::new(point.into())
        .with("place", Value::from(kind))
        .with("name", Value::from(population))
        .with("population", Value::from(population))
}

/// The places, each numbered as the import numbers a node.
fn places() -> Vec<(u64, Feature)> {
    let crowded = corner(8.0, 9.0);
    let alone = corner(11.0, 9.0);
    let node = |id: u64| id << 2;
    vec![
        // Four cities of ten million and more in one cell of zoom 7, and so in one cell at every
        // zoom: three of them are named at 2, and the last when the cells end. Two are of one
        // rank, and the one mapped first is the better.
        (node(1), place("city", "20000000", crowded, [10.0, 10.0])),
        (node(2), place("city", "15000000", crowded, [20.0, 30.0])),
        (node(4), place("city", "12000000", crowded, [40.0, 20.0])),
        (node(3), place("city", "12000000", crowded, [50.0, 60.0])),
        // In the next cell of zoom 7 but the same of zoom 6: alone from 7.
        (node(5), place("city", "11000000", crowded, [100.0, 10.0])),
        // A city of 700,000 and a town of 70,000, each alone in its cell, which the ladder
        // would name at 5 and at 8: a zoom before.
        (node(6), place("city", "700000", alone, [10.0, 10.0])),
        (node(7), place("town", "70000", alone, [500.0, 500.0])),
        // A town the ladder names after the cells end, which is no city, and a district of a
        // million, which is a part of one.
        (node(8), place("town", "50000", alone, [900.0, 900.0])),
        (node(9), place("suburb", "1000000", alone, [1000.0, 1000.0])),
    ]
}

#[test]
fn a_city_is_named_from_the_zoom_its_cell_has_room_for_it() {
    let data = tempfile::tempdir().expect("a directory");
    write(data.path(), arpentry_import::POINTS, &places());
    // The rest of the import, which the recipes read and these places do not.
    rest(data.path());
    derive(
        &arpentry_basemap::recipes(arpentry_basemap::Flavor::default()),
        data.path(),
        &DeriveOptions {
            targets: vec!["point.node".to_owned(), "point.city".to_owned()],
            ..DeriveOptions::default()
        },
    )
    .expect("derived");

    let cities = Collection::open(&data.path().join("point.city")).expect("the cities");
    let zoom = |id: u64| cities.get(id << 2).expect("a city").zooms().min();
    assert_eq!(zoom(1), 2, "the best of a crowded cell");
    assert_eq!(zoom(2), 2, "the second");
    assert_eq!(zoom(3), 2, "the third, mapped first of a tie");
    assert_eq!(zoom(4), 8, "the fourth, which no cell has room for");
    assert_eq!(zoom(5), 7, "alone in a smaller cell");
    assert_eq!(zoom(6), 4, "alone, a zoom before the ladder");
    assert_eq!(zoom(7), 7, "a town alone, a zoom before the ladder");
    assert_eq!(cities.len(), 7, "the cities, and nothing else");

    // Every other point is where it was, and no city is there twice.
    let points = Collection::open(&data.path().join("point.node")).expect("the points");
    let ladder = |id: u64| points.get(id << 2).map(|point| point.zooms().min());
    assert_eq!(
        ladder(8),
        Some(9),
        "the town the ladder names after the cells"
    );
    assert_eq!(ladder(9), Some(9), "the district");
    assert_eq!(ladder(1), None, "a city");
    assert_eq!(points.len(), 2);
}
