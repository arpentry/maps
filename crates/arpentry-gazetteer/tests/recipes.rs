//! The recipes over a small import, derived as the planet is: a city that is a region of its
//! own with a district inside it, as Moscow is; a municipality and the town it is, as
//! Lausanne is; and a municipality named after none of its villages, as Val-de-Ruz is.

use std::path::Path;

use arpentry_collection::{Collection, CollectionWriter, Feature, Value};
use arpentry_pipeline::{DeriveOptions, derive};
use arpentry_search::{Entry, Kind};
use geo::{Geometry, LineString, Point, polygon};

/// Where the import lies, in Web Mercator metres: anywhere will do.
const ORIGIN: [f64; 2] = [700_000.0, 5_900_000.0];

fn at(x: f64, y: f64) -> [f64; 2] {
    [ORIGIN[0] + x, ORIGIN[1] + y]
}

fn boundary(level: &str, name: &str, item: &str, corner: [f64; 2], side: f64) -> Feature {
    let [x, y] = at(corner[0], corner[1]);
    let square: Geometry<f64> =
        polygon![(x: x, y: y), (x: x + side, y: y), (x: x + side, y: y + side), (x: x, y: y + side)]
            .into();
    Feature::new(square)
        .with("boundary", Value::from("administrative"))
        .with("admin_level", Value::from(level))
        .with("name", Value::from(name))
        .with("wikidata", Value::from(item))
}

fn place(kind: &str, name: &str, item: &str, point: [f64; 2]) -> Feature {
    let [x, y] = at(point[0], point[1]);
    Feature::new(Point::new(x, y).into())
        .with("place", Value::from(kind))
        .with("name", Value::from(name))
        .with("wikidata", Value::from(item))
}

fn street(name: &str, from: [f64; 2], to: [f64; 2]) -> Feature {
    let line = LineString::from(vec![
        (at(from[0], from[1])[0], at(from[0], from[1])[1]),
        (at(to[0], to[1])[0], at(to[0], to[1])[1]),
    ]);
    Feature::new(line.into())
        .with("highway", Value::from("residential"))
        .with("name", Value::from(name))
}

fn write(data: &Path, name: &str, features: &[(u64, Feature)]) {
    let mut writer = CollectionWriter::create(&data.join(name)).expect("a writer");
    for (id, feature) in features {
        writer.add(*id, feature).expect("added");
    }
    writer.finish(None).expect("finished");
}

/// The entries the recipes make of the import, as the index reads them.
fn entries() -> Vec<Entry> {
    let data = tempfile::tempdir().expect("a directory");
    write(
        data.path(),
        arpentry_import::AREAS,
        &[
            (1001, boundary("4", "Москва", "Q649", [0.0, 0.0], 10_000.0)),
            (
                1002,
                boundary("8", "Тверской район", "Q1", [1_000.0, 1_000.0], 3_000.0),
            ),
            (
                1003,
                boundary("4", "Vaud", "Q12771", [20_000.0, 0.0], 10_000.0),
            ),
            (
                1004,
                boundary("8", "Lausanne", "Q807", [21_000.0, 1_000.0], 3_000.0),
            ),
            (
                1005,
                boundary("8", "Val-de-Ruz", "Q2", [25_000.0, 1_000.0], 3_000.0),
            ),
            // Two towns of one name, which are two towns, far apart.
            (
                1006,
                boundary("8", "Springfield", "Q28515", [40_000.0, 0.0], 3_000.0),
            ),
            (
                1007,
                boundary("8", "Springfield", "Q49128", [60_000.0, 0.0], 3_000.0),
            ),
        ],
    );
    write(
        data.path(),
        arpentry_import::POINTS,
        &[
            // Moscow's node lies in one of its districts, as the Kremlin does.
            (1, place("city", "Москва", "Q649", [2_000.0, 2_000.0])),
            (2, place("city", "Lausanne", "Q807", [22_000.0, 2_000.0])),
            (3, place("village", "Cernier", "Q68", [26_000.0, 2_000.0])),
            // A canton's label, inside the town that is its capital.
            (4, place("state", "Vaud", "Q12771", [22_500.0, 2_500.0])),
            (
                5,
                place("city", "Springfield", "Q28515", [41_500.0, 1_500.0]),
            ),
            (
                6,
                place("city", "Springfield", "Q49128", [61_500.0, 1_500.0]),
            ),
        ],
    );
    write(
        data.path(),
        arpentry_import::LINES,
        &[
            (
                2001,
                street("Тверская улица", [1_500.0, 1_500.0], [2_500.0, 1_500.0]),
            ),
            (
                2002,
                street("Rue de Bourg", [21_500.0, 1_500.0], [22_500.0, 1_500.0]),
            ),
            (
                2003,
                street(
                    "Rue de l'Epervier",
                    [25_500.0, 1_500.0],
                    [26_500.0, 1_500.0],
                ),
            ),
            (
                2004,
                street("Main Street", [40_500.0, 1_000.0], [42_500.0, 1_000.0]),
            ),
            (
                2005,
                street("Main Street", [60_500.0, 1_000.0], [62_500.0, 1_000.0]),
            ),
        ],
    );

    derive(
        &arpentry_gazetteer::recipes(arpentry_gazetteer::Source::OPENSTREETMAP),
        data.path(),
        &DeriveOptions::default(),
    )
    .expect("derived");
    let places =
        Collection::open(&data.path().join(arpentry_gazetteer::PLACES)).expect("the places");
    // The boundary the merge groups by is the candidates' own, and not left on an entry.
    assert!(!places.header().keys.iter().any(|key| key == "_where"));
    arpentry_gazetteer::entries(&places).collect()
}

fn named<'e>(entries: &'e [Entry], name: &str) -> Vec<&'e Entry> {
    entries
        .iter()
        .filter(|entry| entry.names[0] == name)
        .collect()
}

fn locality<'e>(entries: &'e [Entry], name: &str) -> Option<&'e str> {
    let found = named(entries, name);
    assert_eq!(found.len(), 1, "one {name}");
    found[0].locality.as_deref()
}

#[test]
fn a_street_in_a_city_that_is_a_region_is_in_the_city_not_its_district() {
    let entries = entries();
    assert_eq!(locality(&entries, "Тверская улица"), Some("Москва"));
    // The city's own node, too, which lies in the district.
    assert_eq!(locality(&entries, "Москва"), Some("Москва"));
}

#[test]
fn a_city_mapped_as_a_node_and_a_boundary_is_one_answer() {
    let entries = entries();
    let moscow = named(&entries, "Москва");
    assert_eq!(moscow.len(), 1);
    assert_eq!(moscow[0].kind, Kind::Place);
    let lausanne = named(&entries, "Lausanne");
    assert_eq!(lausanne.len(), 1);
    assert_eq!(lausanne[0].kind, Kind::Place);
}

#[test]
fn a_boundary_that_is_another_thing_stays_an_answer() {
    let entries = entries();
    let kept = |feature: u64| entries.iter().any(|entry| entry.feature == feature);
    // The district inside the city, the canton whose node is a region's label, and the
    // municipality no node is the same item as.
    assert!(kept(1002), "the district");
    assert!(kept(1003), "the canton");
    assert!(kept(1005), "the municipality of villages");
    assert!(
        !kept(1001) && !kept(1004),
        "the outlines of Moscow and Lausanne"
    );
}

#[test]
fn towns_of_one_name_and_their_streets_stay_apart() {
    let entries = entries();
    // Each in a municipality called Springfield: the name of the locality is one, and the
    // boundaries are two.
    assert_eq!(named(&entries, "Springfield").len(), 2);
    assert_eq!(named(&entries, "Main Street").len(), 2);
}

#[test]
fn a_municipality_that_is_no_town_is_named_as_before() {
    let entries = entries();
    assert_eq!(locality(&entries, "Rue de Bourg"), Some("Lausanne"));
    assert_eq!(locality(&entries, "Rue de l'Epervier"), Some("Val-de-Ruz"));
    assert_eq!(locality(&entries, "Cernier"), Some("Val-de-Ruz"));
}
