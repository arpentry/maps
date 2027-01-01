//! The borders over a small import, derived as the planet is: a coast with the sea to the
//! south, a land border that reaches it, the limit of territorial waters out at sea, and a
//! border along the shore.

mod common;

use std::collections::BTreeMap;

use arpentry_basemap::WATER_POLYGONS;
use arpentry_collection::{Collection, Feature, Value};
use arpentry_import::BOUNDARY_LEVEL;
use arpentry_pipeline::{DeriveOptions, derive};
use geo::{Geometry, LineString, polygon};

use common::{rest, write};

/// Where the import lies, in Web Mercator metres: anywhere will do.
const ORIGIN: [f64; 2] = [700_000.0, 5_900_000.0];

/// A way through these points, in metres from the origin, held by boundaries whose lowest
/// level is `held`, and tagged with nothing else.
fn way(points: &[[f64; 2]], held: i64) -> Feature {
    let line: LineString<f64> = points
        .iter()
        .map(|[x, y]| (ORIGIN[0] + x, ORIGIN[1] + y))
        .collect::<Vec<_>>()
        .into();
    Feature::new(line.into()).with(BOUNDARY_LEVEL, Value::Integer(held))
}

/// The borders the recipe draws, by way, with the level each is drawn at.
fn borders() -> BTreeMap<u64, String> {
    let data = tempfile::tempdir().expect("a directory");
    // The sea, south of y = 0, as the water polygons draw it.
    let [x, y] = ORIGIN;
    let sea: Geometry<f64> = polygon![
        (x: x - 50_000.0, y: y - 50_000.0),
        (x: x + 50_000.0, y: y - 50_000.0),
        (x: x + 50_000.0, y: y),
        (x: x - 50_000.0, y: y),
    ]
    .into();
    write(data.path(), WATER_POLYGONS, &[(0, Feature::new(sea))]);
    // What the other recipes read, which the derive asks to find even when it builds only
    // the borders.
    rest(data.path());
    write(
        data.path(),
        arpentry_import::LINES,
        &[
            // A border between two countries, coming down to the coast.
            (1, way(&[[0.0, 20_000.0], [0.0, 0.0]], 2)),
            // The same border on, out to sea.
            (5, way(&[[0.0, 0.0], [0.0, -22_000.0]], 2)),
            // The limit of territorial waters, along the coast 22 km out.
            (9, way(&[[0.0, -22_000.0], [30_000.0, -22_000.0]], 2)),
            // A district's border that runs on a little way past the coast.
            (13, way(&[[10_000.0, 10_000.0], [10_000.0, -1_000.0]], 6)),
            // A border just off the shore, as the low-water line of a county is.
            (17, way(&[[-20_000.0, -100.0], [-5_000.0, -100.0]], 4)),
            // A road along the coast, which is no border.
            (
                21,
                Feature::new(
                    LineString::from(vec![(x - 20_000.0, y + 100.0), (x - 5_000.0, y + 100.0)])
                        .into(),
                )
                .with("highway", Value::from("primary")),
            ),
        ],
    );
    let options = DeriveOptions {
        targets: vec!["boundary".to_owned()],
        ..DeriveOptions::default()
    };
    derive(
        &arpentry_basemap::recipes(arpentry_basemap::Flavor::default()),
        data.path(),
        &options,
    )
    .expect("derived");

    let collection = Collection::open(&data.path().join("boundary")).expect("the borders");
    // A border carries its level and nothing else, its relations' level included.
    assert_eq!(collection.header().keys, ["admin_level"]);
    collection
        .iter()
        .map(|border| {
            let level = border
                .get("admin_level")
                .and_then(|level| level.as_str())
                .expect("a level")
                .to_owned();
            (border.id(), level)
        })
        .collect()
}

#[test]
fn a_border_at_sea_is_not_drawn() {
    let drawn = borders();
    let expected: BTreeMap<u64, String> = [(1, "2"), (13, "6")]
        .into_iter()
        .map(|(id, level)| (id, level.to_owned()))
        .collect();
    assert_eq!(drawn, expected);
}
