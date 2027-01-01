//! The zoom a country or a division of one is first named at, measured from its outline in a
//! small import derived as the planet is: a country, a state paired with its boundary by its
//! Wikidata item and one paired by its name, and the nodes no boundary is the same thing as.

mod common;

use arpentry_collection::{Collection, Feature, Value};
use arpentry_pipeline::{DeriveOptions, derive};
use geo::{Geometry, Point, polygon};

use common::{rest, write};

/// Where the import lies, in Web Mercator metres: anywhere will do, since an outline's room
/// is measured in the plane the screen shows.
const ORIGIN: [f64; 2] = [700_000.0, 5_900_000.0];

/// A square boundary, `side` kilometres across, with its lower left corner at `corner`.
fn boundary(tags: &[(&str, &str)], corner: [f64; 2], side: f64) -> Feature {
    let (x, y) = (ORIGIN[0] + corner[0] * 1e3, ORIGIN[1] + corner[1] * 1e3);
    let side = side * 1e3;
    let square: Geometry<f64> =
        polygon![(x: x, y: y), (x: x + side, y: y), (x: x + side, y: y + side), (x: x, y: y + side)]
            .into();
    tagged(Feature::new(square), tags)
}

/// A node, `at` kilometres from the origin.
fn node(tags: &[(&str, &str)], at: [f64; 2]) -> Feature {
    let point = Point::new(ORIGIN[0] + at[0] * 1e3, ORIGIN[1] + at[1] * 1e3);
    tagged(Feature::new(point.into()), tags)
}

fn tagged(feature: Feature, tags: &[(&str, &str)]) -> Feature {
    tags.iter().fold(feature, |feature, (key, value)| {
        feature.with(key, Value::from(*value))
    })
}

/// The boundaries: a country, two states, and a park with the name of the region inside it.
fn boundaries() -> Vec<(u64, Feature)> {
    let administrative = |level: &'static str, name: &'static str, item: &'static str| {
        [
            ("boundary", "administrative"),
            ("admin_level", level),
            ("name", name),
            ("wikidata", item),
        ]
    };
    vec![
        // 160,000 square kilometres of the plane: a country's name fits from zoom 3.
        (
            1,
            boundary(&administrative("2", "Land", "Q10"), [0.0, 0.0], 400.0),
        ),
        // 90,000: a state's from 4.
        (
            2,
            boundary(&administrative("4", "North", "Q20"), [0.0, 0.0], 300.0),
        ),
        // 10,000: a state's from 6.
        (
            3,
            boundary(&administrative("4", "South", "Q30"), [300.0, 0.0], 100.0),
        ),
        // A protected area of the same name as the region inside it, which is no outline.
        (
            4,
            boundary(
                &[("boundary", "protected_area"), ("name", "Coast")],
                [300.0, 200.0],
                100.0,
            ),
        ),
    ]
}

/// The nodes, each numbered after the boundary it is, if any.
fn nodes() -> Vec<(u64, Feature)> {
    let place = |kind: &'static str, name: &'static str| [("place", kind), ("name", name)];
    let item = |kind: &'static str, name: &'static str, item: &'static str| {
        [("place", kind), ("name", name), ("wikidata", item)]
    };
    vec![
        (10, node(&item("country", "Land", "Q10"), [50.0, 350.0])),
        (20, node(&item("state", "North", "Q20"), [150.0, 150.0])),
        // Paired by its name, as it gives no item.
        (30, node(&place("state", "South"), [350.0, 50.0])),
        // Another item than the boundary it stands in: not the same thing.
        (40, node(&item("state", "North", "Q21"), [100.0, 100.0])),
        (50, node(&place("region", "Coast"), [350.0, 250.0])),
        // A country no boundary is: a disputed one, or one that did not assemble.
        (60, node(&place("country", "Isle"), [500.0, 500.0])),
        // A city in a country is not measured by it.
        (
            70,
            node(
                &[
                    ("place", "city"),
                    ("name", "Town"),
                    ("population", "700000"),
                ],
                [60.0, 360.0],
            ),
        ),
    ]
}

#[test]
fn an_area_is_named_from_the_zoom_its_outline_holds_its_name() {
    let data = tempfile::tempdir().expect("a directory");
    write(data.path(), arpentry_import::AREAS, &boundaries());
    write(data.path(), arpentry_import::POINTS, &nodes());
    // The rest of the import, which the recipes read and these points do not.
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

    let points = Collection::open(&data.path().join("point.node")).expect("the points");
    let zoom = |id: u64| points.get(id).expect("a point").zooms().min();
    assert_eq!(zoom(10), 3, "the country");
    assert_eq!(zoom(20), 4, "the state found by its item");
    assert_eq!(zoom(30), 6, "the state found by its name");
    assert_eq!(zoom(40), 6, "the state of another item, as a settlement");
    assert_eq!(zoom(50), 9, "the region in a park of its name, as a town");
    assert_eq!(zoom(60), 4, "the country without an outline");
    // A city is among the cities, and named a zoom before the ladder would name it, as it is
    // alone in its cell.
    let cities = Collection::open(&data.path().join("point.city")).expect("the cities");
    assert_eq!(
        cities.get(70).expect("the city").zooms().min(),
        4,
        "the city"
    );
}
