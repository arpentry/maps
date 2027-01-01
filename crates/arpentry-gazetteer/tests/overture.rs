//! The recipes over a small source of Overture's, tagged as the basemap tags it: a canton,
//! a point with its area around it; a town, a locality's point in a municipality's area; a
//! district that is an area alone; a street, a listing, and the addresses along the street.

use std::path::Path;

use arpentry_collection::{Collection, CollectionWriter, Feature, Value};
use arpentry_gazetteer::{ADDRESSES, LISTED, Origin, PLACES, Source};
use arpentry_pipeline::{DeriveOptions, derive};
use arpentry_search::{Entry, Kind};
use geo::{Geometry, LineString, Point, polygon};

const SOURCE: Source = Source {
    points: "points",
    lines: "lines",
    areas: "areas",
    origin: Origin::Overture,
};

/// Where the source lies, in Web Mercator metres: anywhere will do.
const ORIGIN: [f64; 2] = [700_000.0, 5_900_000.0];

fn point(x: f64, y: f64) -> Feature {
    Feature::new(Point::new(ORIGIN[0] + x, ORIGIN[1] + y).into())
}

/// The area of a division, a square, at the level OpenStreetMap gives its subtype.
fn area(subtype: &str, level: &str, name: &str, corner: [f64; 2], side: f64) -> Feature {
    let [x, y] = [ORIGIN[0] + corner[0], ORIGIN[1] + corner[1]];
    let square: Geometry<f64> =
        polygon![(x: x, y: y), (x: x + side, y: y), (x: x + side, y: y + side), (x: x, y: y + side)]
            .into();
    Feature::new(square)
        .with("type", Value::from("division_area"))
        .with("subtype", Value::from(subtype))
        .with("boundary", Value::from("administrative"))
        .with("admin_level", Value::from(level))
        .with("name", Value::from(name))
}

/// A division, where its name is written.
fn division(subtype: &str, place: &str, name: &str, at: [f64; 2]) -> Feature {
    point(at[0], at[1])
        .with("type", Value::from("division"))
        .with("subtype", Value::from(subtype))
        .with("place", Value::from(place))
        .with("name", Value::from(name))
}

fn address(number: &str, street: &str, country: &str, at: [f64; 2]) -> Feature {
    point(at[0], at[1])
        .with("type", Value::from("address"))
        .with("addr:housenumber", Value::from(number))
        .with("addr:street", Value::from(street))
        .with("addr:country", Value::from(country))
}

fn write(data: &Path, name: &str, features: &[(u64, Feature)]) {
    let mut writer = CollectionWriter::create(&data.join(name)).expect("a writer");
    for (id, feature) in features {
        writer.add(*id, feature).expect("added");
    }
    writer.finish(None).expect("finished");
}

/// The entries the recipes make of the source: the places, and the addresses.
fn entries() -> (Vec<Entry>, Vec<Entry>) {
    let data = tempfile::tempdir().expect("a directory");
    write(
        data.path(),
        SOURCE.areas,
        &[
            (101, area("region", "4", "Vaud", [0.0, 0.0], 10_000.0)),
            // A district named after its town, which is another thing.
            (
                102,
                area("county", "6", "Lausanne", [500.0, 500.0], 6_000.0),
            ),
            (
                103,
                area("localadmin", "8", "Lausanne", [1_000.0, 1_000.0], 3_000.0),
            ),
        ],
    );
    write(
        data.path(),
        SOURCE.points,
        &[
            (
                1,
                division("region", "state", "Vaud", [5_000.0, 5_000.0])
                    .with("admin_level", Value::from("4"))
                    .with("wikidata", Value::from("Q12771")),
            ),
            (
                2,
                division("locality", "city", "Lausanne", [2_000.0, 2_000.0])
                    .with("wikidata", Value::from("Q807")),
            ),
            (
                3,
                point(2_100.0, 2_100.0)
                    .with("type", Value::from("place"))
                    .with("name", Value::from("Dupont Sanitaire"))
                    .with(LISTED, Value::from("home_service")),
            ),
            (4, address("12", "Rue de Bourg", "CH", [1_600.0, 1_510.0])),
            // The flat above, published as an address of its own a few metres away.
            (5, address("12", "Rue de Bourg", "CH", [1_603.0, 1_512.0])),
            (6, address("14", "Rue de Bourg", "CH", [1_630.0, 1_510.0])),
            // The same number on a street of the same name, in another part of town.
            (7, address("12", "Rue de Bourg", "CH", [3_500.0, 3_500.0])),
        ],
    );
    let line = LineString::from(vec![
        (ORIGIN[0] + 1_500.0, ORIGIN[1] + 1_500.0),
        (ORIGIN[0] + 2_500.0, ORIGIN[1] + 1_500.0),
    ]);
    write(
        data.path(),
        SOURCE.lines,
        &[(
            201,
            Feature::new(line.into())
                .with("highway", Value::from("residential"))
                .with("name", Value::from("Rue de Bourg")),
        )],
    );

    derive(
        &arpentry_gazetteer::recipes(SOURCE),
        data.path(),
        &DeriveOptions::default(),
    )
    .expect("derived");
    let read = |name: &str| {
        let collection = Collection::open(&data.path().join(name)).expect("the collection");
        arpentry_gazetteer::entries(&collection).collect()
    };
    (read(PLACES), read(ADDRESSES))
}

fn named<'e>(entries: &'e [Entry], name: &str) -> Vec<&'e Entry> {
    entries
        .iter()
        .filter(|entry| entry.names[0] == name)
        .collect()
}

#[test]
fn a_division_and_its_area_are_one_answer() {
    let (places, _) = entries();
    let vaud = named(&places, "Vaud");
    assert_eq!(vaud.len(), 1, "the canton, a point and an area");
    assert_eq!(vaud[0].kind, Kind::Administrative);
    assert_eq!(vaud[0].details.identifiers.wikidata, Some(12_771));

    // The town, and the district of its name, which no point is the same division as.
    let kinds: Vec<Kind> = named(&places, "Lausanne")
        .iter()
        .map(|entry| entry.kind)
        .collect();
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains(&Kind::Place) && kinds.contains(&Kind::Administrative));
}

#[test]
fn an_entry_names_no_element_of_openstreetmap() {
    let (places, addresses) = entries();
    for entry in places.iter().chain(&addresses) {
        assert_eq!(entry.feature % 4, 3, "{}", entry.names[0]);
    }
}

#[test]
fn a_street_and_a_listing_are_in_their_town() {
    let (places, _) = entries();
    let street = named(&places, "Rue de Bourg");
    assert_eq!(street.len(), 1);
    assert_eq!(street[0].kind, Kind::Street);
    assert_eq!(street[0].locality.as_deref(), Some("Lausanne"));
    let plumber = named(&places, "Dupont Sanitaire");
    assert_eq!(plumber.len(), 1);
    assert_eq!(plumber[0].kind, Kind::Poi);
}

#[test]
fn an_address_is_an_entry_apart_from_the_places() {
    let (places, addresses) = entries();
    assert!(named(&places, "Rue de Bourg 12").is_empty());

    // One for the two flats of number 12, and one for the same number across town.
    let twelve = named(&addresses, "Rue de Bourg 12");
    assert_eq!(twelve.len(), 2);
    assert_eq!(named(&addresses, "Rue de Bourg 14").len(), 1);
    assert_eq!(addresses.len(), 3);

    let entry = twelve[0];
    assert_eq!(entry.kind, Kind::Other);
    assert_eq!(entry.locality.as_deref(), Some("Lausanne"));
    // Past the street it is on, which answers for its name before its numbers do.
    let street = named(&places, "Rue de Bourg")[0];
    assert!(entry.prominence > street.prominence);
    let said = entry.details.address.as_ref().expect("an address");
    assert_eq!(said.street.as_deref(), Some("Rue de Bourg"));
    assert_eq!(said.housenumber.as_deref(), Some("12"));
}
