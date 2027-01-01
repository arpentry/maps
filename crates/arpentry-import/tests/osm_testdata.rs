//! The osm-testdata grid tests, run through the import.
//!
//! `arpentry-osm` checks its geometry builders against these cases. The import does more
//! than call them: it decides what is an area, leaves untagged elements out, unites the
//! parts of a multipolygon, moves everything to Web Mercator and onto the grid a collection
//! stores coordinates on. So the same cases are run through [`import_osm`], which is what
//! the pipeline reads, and checked against what the import promises:
//!
//! - every case imports, the ones whose data is broken included: what cannot be assembled
//!   is counted, not an error;
//! - every area stored is a valid polygon;
//! - every identifier is its element's, shifted left by two, with the element's kind in
//!   the two low bits;
//! - what a valid case imports is the shape the case expects, and every area it expects is
//!   there.
//!
//! The fixtures are vendored under `crates/arpentry-osm/tests/data/osm-testdata`.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};

use arpentry_collection::{Collection, mercator};
use arpentry_import::{AREAS, LINES, POINTS, import_osm};
use geo::{
    Area, BooleanOps, Coord, Geometry, LineString, MapCoords, MultiPolygon, Polygon, Validation,
};
use wkt::TryFromWkt;

/// The element kinds, as the two low bits of a stored identifier.
const NODE: u64 = 0;
const WAY: u64 = 1;
const RELATION: u64 = 2;

/// How far a coordinate may move on the way through the import, in degrees: to Web Mercator
/// and onto a grid of about a centimetre, and back.
const TOLERANCE: f64 = 1e-6;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../arpentry-osm/tests/data/osm-testdata")
}

/// One grid case.
struct Case {
    id: u64,
    description: String,
    directory: PathBuf,
    /// Whether the fixtures call the data valid. An invalid case describes a file the
    /// builders must survive, not a shape they must produce.
    valid: bool,
    json: serde_json::Value,
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for group in std::fs::read_dir(root())
        .expect("the vendored fixtures")
        .flatten()
    {
        for directory in std::fs::read_dir(group.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let directory = directory.path();
            let Ok(text) = std::fs::read_to_string(directory.join("test.json")) else {
                continue;
            };
            let json: serde_json::Value = serde_json::from_str(&text).expect("a test.json");
            let valid = std::fs::read_to_string(directory.join("result"))
                .is_ok_and(|result| result.trim() == "valid");
            cases.push(Case {
                id: json["test_id"].as_u64().expect("a test id"),
                description: json["description"].as_str().unwrap_or_default().to_owned(),
                directory,
                valid,
                json,
            });
        }
    }
    cases.sort_by_key(|case| case.id);
    assert_eq!(cases.len(), 130, "the grid has 130 cases");
    cases
}

impl Case {
    /// Imports the case's PBF file into a fresh data directory.
    fn import(
        &self,
    ) -> (
        tempfile::TempDir,
        Result<arpentry_import::ImportSummary, arpentry_import::ImportError>,
    ) {
        let data = tempfile::tempdir().unwrap();
        let file = File::open(self.directory.join("data.osm.pbf")).unwrap();
        let summary = import_osm(file, data.path());
        (data, summary)
    }

    /// The shape the case expects of each element, by the identifier the import stores it
    /// under.
    fn expected(&self) -> HashMap<u64, Geometry<f64>> {
        let mut expected = HashMap::new();
        for (name, kind) in [
            ("nodes.wkt", NODE),
            ("ways.wkt", WAY),
            ("relations.wkt", RELATION),
        ] {
            let Ok(text) = std::fs::read_to_string(self.directory.join(name)) else {
                continue;
            };
            for line in text.lines() {
                let Some((id, wkt)) = line.trim().split_once(' ') else {
                    continue;
                };
                if let (Ok(id), Ok(geometry)) = (id.parse::<u64>(), Geometry::try_from_wkt_str(wkt))
                {
                    expected.insert((id << 2) | kind, normalise(geometry));
                }
            }
        }
        for area in self.areas() {
            expected.insert(area.0, area.1);
        }
        expected
    }

    /// The areas the case expects, by stored identifier: a multipolygon states its shape in
    /// `test.json` rather than in a WKT file.
    fn areas(&self) -> Vec<(u64, Geometry<f64>)> {
        let mut areas = Vec::new();
        let Some(groups) = self.json.get("areas").and_then(|areas| areas.as_object()) else {
            return areas;
        };
        for area in groups
            .values()
            .filter_map(|group| group.as_array())
            .flatten()
        {
            let kind = match area["from_type"].as_str() {
                Some("way") => WAY,
                Some("relation") => RELATION,
                _ => continue,
            };
            let (Some(id), Some(wkt)) = (area["from_id"].as_u64(), area["wkt"].as_str()) else {
                continue;
            };
            let geometry = Geometry::try_from_wkt_str(wkt).expect("an area's wkt");
            areas.push(((id << 2) | kind, normalise(geometry)));
        }
        areas
    }
}

/// What an import wrote: each feature's collection and geometry, in degrees, by identifier.
fn imported(data: &Path) -> HashMap<u64, (&'static str, Geometry<f64>)> {
    let mut features = HashMap::new();
    for name in [POINTS, LINES, AREAS] {
        let collection = Collection::open(&data.join(name)).unwrap();
        for feature in collection.iter() {
            let degrees = feature.geometry().map_coords(|c| {
                let [x, y] = mercator::to_degrees(c.x, c.y);
                Coord { x, y }
            });
            features.insert(feature.id(), (name, degrees));
        }
    }
    features
}

/// The fixtures spell a closed way as a `LINESTRING` and a single-ring area as a
/// `MULTIPOLYGON`, where the import stores a `POLYGON` for both. A closed way the import
/// keeps as a line is compared as one ([`as_stored`]).
fn normalise(geometry: Geometry<f64>) -> Geometry<f64> {
    match geometry {
        Geometry::LineString(line) if line.is_closed() && line.0.len() >= 4 => {
            Geometry::Polygon(Polygon::new(line, Vec::new()))
        }
        Geometry::MultiPolygon(multi) if multi.0.len() == 1 => {
            Geometry::Polygon(multi.0.into_iter().next().expect("one polygon"))
        }
        other => other,
    }
}

/// The shape a case expects, as the collection the import stored the element in holds it: a
/// closed way in `osm.lines` -- the ring of an enclave in an administrative boundary, which
/// outlines nothing of its own -- is the line the fixture spells, not the area it encloses.
fn as_stored(expected: &Geometry<f64>, collection: &str) -> Geometry<f64> {
    match expected {
        Geometry::Polygon(ring) if collection == LINES && ring.interiors().is_empty() => {
            Geometry::LineString(ring.exterior().clone())
        }
        other => other.clone(),
    }
}

/// Whether two geometries describe the same shape: areas cover the same ground, lines run
/// through the same positions either way, points coincide.
fn same_shape(expected: &Geometry<f64>, actual: &Geometry<f64>) -> bool {
    let areal = |geometry: &Geometry<f64>| match geometry {
        Geometry::Polygon(polygon) => Some(MultiPolygon::new(vec![polygon.clone()])),
        Geometry::MultiPolygon(polygons) => Some(polygons.clone()),
        _ => None,
    };
    match (areal(expected), areal(actual)) {
        (Some(expected), Some(actual)) => {
            let difference = expected.xor(&actual).unsigned_area();
            difference <= 1e-4 * expected.unsigned_area().max(actual.unsigned_area())
        }
        (None, None) => match (expected, actual) {
            (Geometry::Point(a), Geometry::Point(b)) => near(a.0, b.0),
            (Geometry::LineString(a), Geometry::LineString(b)) => same_line(a, b),
            _ => false,
        },
        _ => false,
    }
}

fn near(a: Coord<f64>, b: Coord<f64>) -> bool {
    (a.x - b.x).abs() < TOLERANCE && (a.y - b.y).abs() < TOLERANCE
}

fn same_line(expected: &LineString<f64>, actual: &LineString<f64>) -> bool {
    let matches = |a: &[Coord<f64>], b: &[Coord<f64>]| {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| near(*a, *b))
    };
    let reversed: Vec<Coord<f64>> = actual.0.iter().rev().copied().collect();
    matches(&expected.0, &actual.0) || matches(&expected.0, &reversed)
}

#[test]
fn every_case_imports_into_valid_areas_under_the_identifiers_of_its_elements() {
    let mut failures = Vec::new();
    for case in cases() {
        let (data, summary) = case.import();
        if let Err(error) = summary {
            failures.push(format!(
                "{} ({}): the import failed: {error}",
                case.id, case.description
            ));
            continue;
        }
        for (id, (collection, geometry)) in imported(data.path()) {
            let kind = id & 3;
            let expected_kinds: &[u64] = match collection {
                POINTS => &[NODE],
                LINES => &[WAY],
                _ => &[WAY, RELATION],
            };
            if !expected_kinds.contains(&kind) {
                failures.push(format!(
                    "{}: {collection} holds {id}, of kind {kind}",
                    case.id
                ));
            }
            // Every element of a case is numbered after it: case 700 has way 700800.
            if (id >> 2) / 1000 != case.id {
                failures.push(format!("{}: {id} is not an element of the case", case.id));
            }
            if collection == AREAS && !geometry.is_valid() {
                failures.push(format!(
                    "{} ({}): area {} is not a valid polygon",
                    case.id,
                    case.description,
                    id >> 2
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_valid_case_imports_the_shapes_it_expects() {
    let (mut compared, mut areas) = (0, 0);
    let mut failures = Vec::new();
    for case in cases().into_iter().filter(|case| case.valid) {
        let (data, summary) = case.import();
        summary.unwrap();
        let imported = imported(data.path());
        let expected = case.expected();

        for (id, (collection, actual)) in &imported {
            let Some(expected) = expected.get(id) else {
                continue;
            };
            let expected = as_stored(expected, collection);
            compared += 1;
            if !same_shape(&expected, actual) {
                failures.push(format!(
                    "{} ({}): {collection} {}:\n  expected {expected:?}\n  imported {actual:?}",
                    case.id,
                    case.description,
                    id >> 2
                ));
            }
        }
        // The other way round, for the areas: an area the case expects that the import left
        // out would pass the loop above by never being compared.
        for (id, _) in case.areas() {
            areas += 1;
            if !matches!(imported.get(&id), Some((AREAS, _))) {
                failures.push(format!(
                    "{} ({}): area {} was not imported as an area",
                    case.id,
                    case.description,
                    id >> 2
                ));
            }
        }
    }
    println!("{compared} imported shapes compared, {areas} expected areas looked for");
    // The valid cases expect 69 areas; the other 58 of the grid's are in cases whose data
    // is broken. Fewer would mean cases went missing, not that assembly got better.
    assert_eq!(areas, 69, "the valid cases expect 69 areas");
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
