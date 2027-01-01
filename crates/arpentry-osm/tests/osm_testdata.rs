//! The osm-testdata grid tests, ported from the Java `OsmDataTest`.
//!
//! Each grid case is a tiny dataset in both formats next to the geometries it should
//! produce, which makes it the sharpest check on the geometry builders: 102 of the 130 cases
//! are multipolygons, the part of the port with no direct counterpart in the `geo` crate.
//!
//! The fixtures are vendored under `tests/data/osm-testdata`; see the README beside them.

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use arpentry_osm::geometry::GeometryBuilder;
use arpentry_osm::{Entity, pbf, xml};
use geo::algorithm::bool_ops::BooleanOps;
use geo::{Area, Geometry, LineString, MultiPolygon, Polygon};
use wkt::TryFromWkt;

/// Where the grid fixtures live.
fn testdata() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/osm-testdata")
}

#[test]
fn builds_the_geometries_of_the_grid_tests() {
    let root = testdata();

    let mut cases = 0;
    let mut compared = 0;
    // Counted separately so that the test cannot pass by comparing nothing but points: the
    // relation assembly is the part of the port with no counterpart to lean on.
    let mut areas = 0;
    let mut failures = Vec::new();
    for case in grid_cases(&root) {
        cases += 1;
        let expected = case.expected_geometries();
        for format in ["osm", "pbf"] {
            let built = case.build(format);
            for (id, actual) in &built {
                let Some(expected) = expected.get(id) else {
                    continue;
                };
                compared += 1;
                if matches!(actual, Geometry::Polygon(_) | Geometry::MultiPolygon(_)) {
                    areas += 1;
                }
                if !topologically_equal(expected, actual) {
                    failures.push(format!(
                        "{} ({format}) #{id}: {}\n  expected: {expected:?}\n  actual:   {actual:?}",
                        case.id, case.description
                    ));
                }
            }
        }
    }

    assert!(cases > 0, "no grid cases found under {}", root.display());
    println!("{cases} grid cases, {compared} geometries compared, {areas} of them areas");
    assert!(
        areas > 100,
        "only {areas} areas compared: the fixtures are not exercising the \
             relation and way assembly"
    );
    assert!(
        failures.is_empty(),
        "{} of {compared} geometries differ:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
}

/// One grid case: a dataset in both formats and the geometries it should produce.
struct Case {
    id: u64,
    description: String,
    directory: PathBuf,
    json: serde_json::Value,
}

impl Case {
    /// Reads the dataset and builds a geometry for every element that gets one.
    fn build(&self, format: &str) -> HashMap<i64, Geometry<f64>> {
        let mut builder = GeometryBuilder::new();
        let mut geometries = HashMap::new();
        let mut collect = |entity: &Entity, builder: &mut GeometryBuilder| {
            if let (Some(id), Some(geometry)) = (entity.id(), builder.build(entity)) {
                geometries.insert(id, geometry);
            }
        };
        if format == "pbf" {
            let reader = pbf::Reader::open(self.directory.join("data.osm.pbf")).unwrap();
            for entity in reader.entities() {
                collect(&entity.expect("a grid fixture reads"), &mut builder);
            }
        } else {
            let file = BufReader::new(File::open(self.directory.join("data.osm")).unwrap());
            for entity in xml::entities(file) {
                collect(&entity.expect("a grid fixture reads"), &mut builder);
            }
        }
        geometries
    }

    /// The geometries the case says it should produce, by element identifier.
    fn expected_geometries(&self) -> HashMap<i64, Geometry<f64>> {
        let mut expected = HashMap::new();
        for name in ["nodes.wkt", "ways.wkt", "relations.wkt"] {
            let Ok(text) = std::fs::read_to_string(self.directory.join(name)) else {
                continue;
            };
            for line in text.lines() {
                let Some((id, wkt)) = line.trim().split_once(' ') else {
                    continue;
                };
                let (Ok(id), Ok(geometry)) = (
                    id.trim().parse::<i64>(),
                    Geometry::try_from_wkt_str(wkt.trim()),
                ) else {
                    continue;
                };
                expected.insert(id, normalise(geometry));
            }
        }
        // A multipolygon relation states its expected area in the case description instead.
        if let Some(areas) = self.json.get("areas").and_then(|areas| areas.as_object()) {
            for group in areas.values() {
                for area in group.as_array().into_iter().flatten() {
                    let (Some(id), Some(text)) = (
                        area.get("from_id").and_then(serde_json::Value::as_i64),
                        area.get("wkt").and_then(serde_json::Value::as_str),
                    ) else {
                        continue;
                    };
                    if let Ok(geometry) = Geometry::try_from_wkt_str(text) {
                        expected.insert(id, normalise(geometry));
                    }
                }
            }
        }
        expected
    }
}

/// Walks the grid directories, keeping the cases the fixtures mark as valid.
fn grid_cases(root: &Path) -> Vec<Case> {
    let mut cases = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                stack.push(entry.path());
            }
        }
        let json = directory.join("test.json");
        if !json.is_file() {
            continue;
        }
        // A case marked anything but "valid" describes a file the fixtures expect to be
        // rejected, which is not what these builders are being measured on.
        let valid = std::fs::read_to_string(directory.join("result"))
            .is_ok_and(|result| result.trim() == "valid");
        if !valid {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&json) else {
            continue;
        };
        let Ok(json): Result<serde_json::Value, _> = serde_json::from_str(&text) else {
            continue;
        };
        cases.push(Case {
            id: json
                .get("test_id")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            description: json
                .get("description")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            directory,
            json,
        });
    }
    cases.sort_by_key(|case| case.id);
    cases
}

/// Puts an expected geometry into the form the builders produce.
///
/// The fixtures spell a closed way as a `LINESTRING` and a single-ring area as a
/// `MULTIPOLYGON`, where the builders produce a `POLYGON` for both.
fn normalise(geometry: Geometry<f64>) -> Geometry<f64> {
    match geometry {
        Geometry::LineString(line) if line.is_closed() && line.0.len() >= 4 => {
            Geometry::Polygon(Polygon::new(line, Vec::new()))
        }
        Geometry::MultiPolygon(multi) if multi.0.len() == 1 => {
            Geometry::Polygon(multi.0.into_iter().next().unwrap())
        }
        other => other,
    }
}

/// Whether two geometries describe the same shape.
///
/// A stand-in for the `equalsTopo` of the Java test, which the `geo` crate has no equivalent
/// of: areas are compared by the area of their symmetric difference, and lines by their
/// positions, in either direction, at the resolution the fixtures are written to.
fn topologically_equal(expected: &Geometry<f64>, actual: &Geometry<f64>) -> bool {
    /// The fixtures state coordinates to two decimals.
    const TOLERANCE: f64 = 5e-3;

    match (areal(expected), areal(actual)) {
        (Some(expected), Some(actual)) => {
            let difference = expected.xor(&actual).unsigned_area();
            // A relation whose rings differ shows up as a difference of the order of the
            // shape itself, so the comparison is against the larger of the two areas.
            let scale = expected
                .unsigned_area()
                .max(actual.unsigned_area())
                .max(1.0);
            difference / scale < 1e-6
        }
        (None, None) => match (expected, actual) {
            (Geometry::Point(expected), Geometry::Point(actual)) => {
                (expected.x() - actual.x()).abs() < TOLERANCE
                    && (expected.y() - actual.y()).abs() < TOLERANCE
            }
            (Geometry::LineString(expected), Geometry::LineString(actual)) => {
                same_line(expected, actual, TOLERANCE)
            }
            _ => false,
        },
        // One is an area and the other is not, which is a real disagreement.
        _ => false,
    }
}

fn areal(geometry: &Geometry<f64>) -> Option<MultiPolygon<f64>> {
    match geometry {
        Geometry::Polygon(polygon) => Some(MultiPolygon::new(vec![polygon.clone()])),
        Geometry::MultiPolygon(multi) => Some(multi.clone()),
        _ => None,
    }
}

/// Whether two lines run through the same positions, in either direction.
fn same_line(expected: &LineString<f64>, actual: &LineString<f64>, tolerance: f64) -> bool {
    let matches = |a: &[geo::Coord<f64>], b: &[geo::Coord<f64>]| {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(a, b)| (a.x - b.x).abs() < tolerance && (a.y - b.y).abs() < tolerance)
    };
    let reversed: Vec<_> = actual.0.iter().copied().rev().collect();
    matches(&expected.0, &actual.0) || matches(&expected.0, &reversed)
}
