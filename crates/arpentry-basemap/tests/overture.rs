//! The Overture flavor over a small import: Overture's features, as the import flattens
//! them, tagged as OpenStreetMap tags them, and read by the recipes both flavors share.

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use arpentry_basemap::Flavor;
use arpentry_collection::{Collection, Feature, Value};
use arpentry_import::{OVERTURE_AREAS, OVERTURE_LINES, OVERTURE_POINTS};
use arpentry_pipeline::{DeriveOptions, derive};
use geo::{Geometry, LineString, Point, polygon};

use common::{rest, write};

/// Where the import lies, in Web Mercator metres: anywhere will do.
const ORIGIN: [f64; 2] = [700_000.0, 5_900_000.0];

fn line() -> Geometry<f64> {
    let [x, y] = ORIGIN;
    LineString::from(vec![(x, y), (x + 100.0, y)]).into()
}

fn square() -> Geometry<f64> {
    let [x, y] = ORIGIN;
    polygon![(x: x, y: y), (x: x + 20.0, y: y), (x: x + 20.0, y: y + 20.0), (x: x, y: y + 20.0)]
        .into()
}

fn point() -> Geometry<f64> {
    Point::new(ORIGIN[0] + 10.0, ORIGIN[1] + 10.0).into()
}

/// A feature of Overture's type, with these tags.
fn feature(geometry: Geometry<f64>, kind: &str, tags: &[(&str, Value)]) -> Feature {
    tags.iter().fold(
        Feature::new(geometry).with("type", Value::from(kind)),
        |feature, (key, value)| feature.with(key, value.clone()),
    )
}

/// The tags of the features of a derived collection, by identifier, as text.
fn tags(data: &Path, name: &str) -> BTreeMap<u64, BTreeMap<String, String>> {
    Collection::open(&data.join(name))
        .expect("the collection")
        .iter()
        .map(|feature| {
            let tags = feature
                .tags()
                .map(|(key, value)| {
                    let value = Value::from(value);
                    let text = value
                        .as_str()
                        .map_or_else(|| format!("{value:?}"), str::to_owned);
                    (key.to_owned(), text)
                })
                .collect();
            (feature.id(), tags)
        })
        .collect()
}

/// The lines of the import: two roads, two railways, a river, three borders, a connector and
/// a bridge of the base theme.
fn lines() -> Vec<(u64, Feature)> {
    let text = Value::from;
    vec![
        (
            1,
            feature(
                line(),
                "segment",
                &[
                    ("subtype", text("road")),
                    ("class", text("primary")),
                    ("is_link", Value::Bool(true)),
                    ("is_bridge", Value::Bool(true)),
                    ("level", Value::Integer(1)),
                    ("name", text("Pont Bessières")),
                ],
            ),
        ),
        (
            2,
            feature(
                line(),
                "segment",
                &[("subtype", text("rail")), ("class", text("narrow_gauge"))],
            ),
        ),
        // A river of the base theme, with the tag it was made from.
        (3, feature(line(), "water", &[("waterway", text("river"))])),
        // A border at sea, and one on land.
        (
            4,
            feature(
                line(),
                "division_boundary",
                &[
                    ("subtype", text("country")),
                    ("is_land", Value::Bool(false)),
                ],
            ),
        ),
        (
            5,
            feature(
                line(),
                "division_boundary",
                &[
                    ("subtype", text("region")),
                    ("admin_level", Value::Integer(1)),
                ],
            ),
        ),
        // What the map draws nothing of.
        (6, feature(line(), "connector", &[])),
        // A track no train runs on any more.
        (
            7,
            feature(
                line(),
                "segment",
                &[
                    ("subtype", text("rail")),
                    ("class", text("unknown")),
                    ("is_disused", Value::Bool(true)),
                ],
            ),
        ),
        // A private street, one-way.
        (
            8,
            feature(
                line(),
                "segment",
                &[
                    ("subtype", text("road")),
                    ("class", text("residential")),
                    ("denied_heading", text("backward")),
                    ("access_restriction", text("as_private")),
                ],
            ),
        ),
        // A border two countries dispute.
        (
            9,
            feature(
                line(),
                "division_boundary",
                &[
                    ("subtype", text("country")),
                    ("is_disputed", Value::Bool(true)),
                ],
            ),
        ),
        // A bridge of the base theme, with the tags of the road a segment already is.
        (
            10,
            feature(
                line(),
                "infrastructure",
                &[
                    ("subtype", text("bridge")),
                    ("highway", text("track")),
                    ("bridge", text("yes")),
                ],
            ),
        ),
    ]
}

/// The areas of the import: a building and a wood.
fn areas() -> Vec<(u64, Feature)> {
    let text = Value::from;
    vec![
        (
            1,
            feature(
                square(),
                "building",
                &[
                    ("height", Value::Float(12.5)),
                    ("num_floors", Value::Integer(4)),
                ],
            ),
        ),
        (
            2,
            feature(square(), "land_use", &[("landuse", text("forest"))]),
        ),
    ]
}

/// The points of the import: a city, a municipality, a district, a square, four listings and
/// an address.
fn points() -> Vec<(u64, Feature)> {
    let text = Value::from;
    vec![
        (
            1,
            feature(
                point(),
                "division",
                &[
                    ("subtype", text("locality")),
                    ("class", text("city")),
                    ("capital_of", text("region")),
                    ("name", text("Lausanne")),
                ],
            ),
        ),
        // A municipality's seat is no capital, and a municipality no place of its own.
        (
            2,
            feature(point(), "division", &[("subtype", text("localadmin"))]),
        ),
        (
            3,
            feature(
                point(),
                "place",
                &[
                    ("basic_category", text("restaurant")),
                    ("confidence", Value::Float(0.9)),
                    ("operating_status", text("open")),
                ],
            ),
        ),
        // A listing Overture doubts, and one of a kind the map has no icon for, which is
        // kept for its name.
        (
            4,
            feature(
                point(),
                "place",
                &[
                    ("basic_category", text("restaurant")),
                    ("confidence", Value::Float(0.4)),
                    ("operating_status", text("open")),
                ],
            ),
        ),
        (
            5,
            feature(
                point(),
                "place",
                &[
                    ("name", text("Etude du Lac")),
                    ("basic_category", text("attorney_or_law_firm")),
                    ("confidence", Value::Float(0.9)),
                    ("operating_status", text("open")),
                    ("website", text("https://etudedulac.ch")),
                    ("freeform", text("Avenue de Rhodanie 2")),
                    ("postcode", text("1007")),
                    ("locality", text("Lausanne")),
                ],
            ),
        ),
        // A district is an outline, and no place at a point.
        (
            6,
            feature(point(), "division", &[("subtype", text("county"))]),
        ),
        (
            7,
            feature(point(), "division", &[("subtype", text("microhood"))]),
        ),
        // A category in Overture's own words, of a listing that does not say it is open.
        (
            8,
            feature(
                point(),
                "place",
                &[
                    ("basic_category", text("pharmacy_and_drug_store")),
                    ("confidence", Value::Float(0.9)),
                ],
            ),
        ),
        // And one that says it has closed.
        (
            10,
            feature(
                point(),
                "place",
                &[
                    ("basic_category", text("restaurant")),
                    ("confidence", Value::Float(0.9)),
                    ("operating_status", text("permanently_closed")),
                ],
            ),
        ),
        // An address, in the building.
        (
            9,
            feature(
                point(),
                "address",
                &[("number", text("12")), ("street", text("Rue du Lac"))],
            ),
        ),
    ]
}

/// Derives these collections of the Overture flavor over a small import of every kind of
/// feature the recipes tag.
fn derived(targets: &[&str]) -> tempfile::TempDir {
    let data = tempfile::tempdir().expect("a directory");
    write(data.path(), OVERTURE_LINES, &lines());
    write(data.path(), OVERTURE_AREAS, &areas());
    write(data.path(), OVERTURE_POINTS, &points());
    rest(data.path());
    let options = DeriveOptions {
        targets: targets.iter().map(|&target| target.to_owned()).collect(),
        ..DeriveOptions::default()
    };
    derive(
        &arpentry_basemap::recipes(Flavor::Overture),
        data.path(),
        &options,
    )
    .expect("derived");
    data
}

#[test]
fn lines_are_tagged_from_their_class() {
    let data = derived(&["tagged.lines"]);
    let lines = tags(data.path(), "tagged.lines");
    // Neither the border at sea, nor the disputed one, nor the connector.
    assert_eq!(
        lines.keys().copied().collect::<Vec<_>>(),
        [1, 2, 3, 5, 7, 8, 10]
    );

    let road = &lines[&1];
    assert_eq!(road["highway"], "primary_link");
    assert_eq!(road["bridge"], "yes");
    assert_eq!(road["layer"], "Integer(1)");
    assert_eq!(road["name"], "Pont Bessières");
    assert!(!road.contains_key("tunnel"));

    assert_eq!(lines[&2]["railway"], "rail");
    assert_eq!(lines[&3]["waterway"], "river");
    // At the level OpenStreetMap gives a region, not Overture's own.
    assert_eq!(lines[&5]["boundary"], "administrative");
    assert_eq!(lines[&5]["admin_level"], "4");

    assert_eq!(lines[&7]["railway"], "disused");
    assert_eq!(lines[&8]["oneway"], "yes");
    assert_eq!(lines[&8]["access"], "private");
    // The bridge is kept, and is no second road.
    assert_eq!(lines[&10]["bridge"], "yes");
    assert!(!lines[&10].contains_key("highway"));
}

#[test]
fn areas_and_points_are_tagged_from_their_class() {
    let data = derived(&["tagged.areas", "tagged.points"]);
    let areas = tags(data.path(), "tagged.areas");
    assert_eq!(areas[&1]["building"], "yes");
    assert_eq!(areas[&1]["building:levels"], "Integer(4)");
    assert_eq!(areas[&2]["landuse"], "forest");

    let points = tags(data.path(), "tagged.points");
    assert_eq!(
        points.keys().copied().collect::<Vec<_>>(),
        [1, 3, 5, 7, 8, 9]
    );
    assert_eq!(points[&1]["place"], "city");
    assert_eq!(points[&1]["capital"], "4");
    assert_eq!(points[&3]["amenity"], "restaurant");
    // Said in Overture's word, under a key no layer draws by.
    assert_eq!(points[&5]["_listed"], "attorney_or_law_firm");
    // With its address as OpenStreetMap tags one.
    assert_eq!(points[&5]["addr:street"], "Avenue de Rhodanie 2");
    assert_eq!(points[&5]["addr:postcode"], "1007");
    assert_eq!(points[&5]["addr:city"], "Lausanne");
    assert_eq!(points[&7]["place"], "square");
    assert_eq!(points[&8]["amenity"], "pharmacy");
    assert_eq!(points[&9]["addr:housenumber"], "12");
}

#[test]
fn the_shared_recipes_read_the_tagged_collections() {
    let data = derived(&["highway", "building", "point.node"]);
    // The two roads, and not the bridge of the base theme over one of them.
    assert_eq!(tags(data.path(), "highway").len(), 2);

    let buildings = tags(data.path(), "building");
    // As high as Overture says it stands.
    assert_eq!(buildings[&1]["extrusion:height"], "Float(12.5)");
    // Numbered by the address standing in it.
    assert_eq!(buildings[&1]["addr:housenumber"], "12");

    // A point of this flavor names no OpenStreetMap element: its identifier is not one.
    let points = tags(data.path(), "point.node");
    assert_eq!(points[&3]["amenity"], "restaurant");
    assert!(!points[&3].contains_key("osm_id"));
}

#[test]
fn the_gazetteer_is_built_from_the_tagged_collections() {
    let data = derived(&["places", "places.address"]);
    let names = |collection: &str| -> Vec<String> {
        tags(data.path(), collection)
            .values()
            .map(|tags| tags["name"].clone())
            .collect()
    };
    let places = names("places");
    // The town, the road, and the listing the map does not draw.
    for name in ["Lausanne", "Pont Bessières", "Etude du Lac"] {
        assert!(places.iter().any(|place| place == name), "{name}");
    }
    // The listing keeps what a reader reaches it by.
    let listing = tags(data.path(), "places")
        .into_values()
        .find(|tags| tags["name"] == "Etude du Lac")
        .unwrap();
    assert_eq!(listing["website"], "https://etudedulac.ch");
    assert_eq!(listing["addr:street"], "Avenue de Rhodanie 2");
    // The address, an entry apart, named as it is written.
    assert_eq!(names("places.address"), ["Rue du Lac 12"]);
}

#[test]
fn the_land_cover_is_the_band_made_for_the_small_scales() {
    let cover = |subtype: &str, max_zoom: i64| {
        feature(
            square(),
            "land_cover",
            &[
                ("subtype", Value::from(subtype)),
                ("max_zoom", Value::Integer(max_zoom)),
            ],
        )
    };
    let data = tempfile::tempdir().expect("a directory");
    write(
        data.path(),
        OVERTURE_AREAS,
        &[
            (1, cover("forest", 7)),
            // The band of the large scales, which the map draws from other areas.
            (2, cover("forest", 15)),
            (
                3,
                feature(square(), "land", &[("subtype", Value::from("forest"))]),
            ),
        ],
    );
    rest(data.path());
    let options = DeriveOptions {
        targets: vec!["landcover".to_owned(), "tagged.areas".to_owned()],
        ..DeriveOptions::default()
    };
    derive(
        &arpentry_basemap::recipes(Flavor::Overture),
        data.path(),
        &options,
    )
    .expect("derived");

    let cover = tags(data.path(), "landcover");
    assert_eq!(cover.keys().copied().collect::<Vec<_>>(), [1]);
    assert_eq!(cover[&1]["landcover"], "forest");
    // And it is no area of OpenStreetMap's tags.
    let tagged = tags(data.path(), "tagged.areas");
    assert_eq!(tagged.keys().copied().collect::<Vec<_>>(), [3]);
}
