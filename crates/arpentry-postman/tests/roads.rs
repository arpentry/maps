//! Circuits over a routing archive, from a request to the line walked.

use arpentry_postman::{Limits, Request, circuit};
use arpentry_routing::archive::{Layout, write};
use arpentry_routing::graph::Way;
use arpentry_routing::hierarchy::Contracted;
use arpentry_routing::profile::Speeds;
use arpentry_routing::{Class, Graph, Point, Profile, Router};
use serde_json::Value;

/// The latitude of the grid's first row.
const SOUTH: f64 = 46.0;

/// A grid of `side` by `side` junctions about 100 m apart. Its first row is a service road,
/// the second a one-way street, and every other street a two-way residential one.
fn grid(side: u32) -> Graph {
    let mut points = Vec::new();
    for y in 0..side {
        for x in 0..side {
            points.push(Point::from_degrees(
                7.0 + f64::from(x) * 0.0013,
                SOUTH + f64::from(y) * 0.0009,
            ));
        }
    }
    let speeds = |forward: u8, backward: u8| [Speeds { forward, backward }; 3];
    let id = |x: u32, y: u32| y * side + x;
    let mut ways = Vec::new();
    for y in 0..side {
        for x in 0..side {
            for (dx, dy) in [(1, 0), (0, 1)] {
                let (nx, ny) = (x + dx, y + dy);
                if nx >= side || ny >= side {
                    continue;
                }
                let (tail, head) = (id(x, y), id(nx, ny));
                let along = dy == 0;
                let (speeds, class) = match y {
                    0 if along => (speeds(30, 30), Class::Service),
                    1 if along => (speeds(30, 0), Class::Local),
                    _ => (speeds(30, 30), Class::Local),
                };
                ways.push(Way {
                    tail,
                    head,
                    shape: vec![points[tail as usize], points[head as usize]],
                    heights: Vec::new(),
                    stretches: Vec::new(),
                    speeds,
                    class,
                });
            }
        }
    }
    Graph::new(points, ways)
}

async fn router(directory: &tempfile::TempDir) -> Router<std::fs::File> {
    let path = directory.path().join("car.routing");
    let contracted = Contracted::new(grid(12));
    let layout = Layout {
        zoom: 16,
        ..Layout::default()
    };
    write(&contracted.customize(Profile::Car), layout, &path).unwrap();
    Router::open(std::fs::File::open(&path).unwrap())
        .await
        .unwrap()
}

/// The whole grid but its last column and row.
const REGION: &str = r#"{"type":"Polygon","coordinates":[[
    [6.9995,45.9995],[7.0136,45.9995],[7.0136,46.0095],[6.9995,46.0095],[6.9995,45.9995]]]}"#;

fn coordinates(answer: &Value) -> Vec<[f64; 2]> {
    answer["geometry"]["coordinates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|position| [position[0].as_f64().unwrap(), position[1].as_f64().unwrap()])
        .collect()
}

/// Whether the walk goes along the first row, from one of its junctions to the next.
fn along_the_first_row(line: &[[f64; 2]]) -> bool {
    let first = |[_, lat]: [f64; 2]| (lat - SOUTH).abs() < 1e-9;
    line.windows(2).any(|pair| first(pair[0]) && first(pair[1]))
}

#[tokio::test]
async fn a_circuit_covers_its_region_and_comes_back() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(&directory).await;
    for variant in ["directed", "undirected"] {
        let request =
            Request::parse([("geometry", REGION), ("variant", variant)], Profile::Car).unwrap();
        router.forget();
        let answered = circuit(&router, &request, Limits::NONE).await.unwrap();
        let answer = &answered.answer;
        let properties = &answer["properties"];
        assert_eq!(properties["variant"], variant);
        assert_eq!(properties["profile"], "car");
        assert_eq!(properties["left_out"]["count"], 0);
        // Cold: the page that says where the region's tiles are, then the tiles.
        assert_eq!(answered.reads.rounds, 2);
        let line = coordinates(answer);
        assert_eq!(line.first(), line.last(), "{variant}: the walk comes back");
        assert!(along_the_first_row(&line), "{variant}");
        let time = properties["time"].as_u64().unwrap();
        let service = properties["service"]["time"].as_u64().unwrap();
        let deadhead = properties["deadhead"]["time"].as_u64().unwrap();
        assert_eq!(time, service + deadhead);
        // The streets whose middle is inside: along the eleven rows inside, ten each, and
        // up the eleven columns inside, eleven each -- the last half in the region.
        let streets = 11 * 10 + 11 * 11;
        let metres = properties["service"]["distance"].as_f64().unwrap();
        let expected = match variant {
            // Two-way streets twice, and the one-way row once.
            "directed" => f64::from(2 * streets - 10) * 100.0,
            _ => f64::from(streets) * 100.0,
        };
        assert!(
            (metres - expected).abs() < expected * 0.01,
            "{variant}: {metres} m against about {expected}"
        );
        if variant == "directed" {
            assert_eq!(properties["against"], 0);
        }
    }
}

#[tokio::test]
async fn a_class_left_out_is_neither_covered_nor_walked() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(&directory).await;
    for variant in ["directed", "undirected"] {
        let request = Request::parse(
            [
                ("geometry", REGION),
                ("variant", variant),
                ("classes", "local"),
            ],
            Profile::Car,
        )
        .unwrap();
        let answered = circuit(&router, &request, Limits::NONE).await.unwrap();
        assert_eq!(
            answered.answer["properties"]["classes"],
            serde_json::json!(["local"])
        );
        assert!(
            !along_the_first_row(&coordinates(&answered.answer)),
            "{variant}"
        );
    }
}

#[tokio::test]
async fn a_region_too_large_is_refused_before_it_is_read() {
    let directory = tempfile::tempdir().unwrap();
    let router = router(&directory).await;
    let request = Request::parse([("geometry", REGION)], Profile::Car).unwrap();
    let limits = Limits {
        tiles: 1,
        required: usize::MAX,
    };
    let refused = circuit(&router, &request, limits).await.unwrap_err();
    assert!(refused.to_string().contains("tiles"), "{refused}");
}
