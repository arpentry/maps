//! A circuit over the roads of a routing archive.

use arpentry_io::AsyncReadAt;
use arpentry_routing::{AreaEdge, Point, Reads, Router};
use serde_json::Value;

use crate::network::Road;
use crate::request::Request;
use crate::solve::solve;

/// How far past the region a circuit may go to get from one of its roads to the next, in
/// metres: enough to come back round a block, or a one-way street's way back.
pub const MARGIN: f64 = 1000.0;

/// The most a circuit may ask: what keeps it within a Worker's memory and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Snap tiles the region and its margin span: the most a circuit reads, counted
    /// before any is read.
    pub tiles: usize,
    /// Roads to cover.
    pub required: usize,
}

impl Limits {
    /// No limit, for the command line.
    pub const NONE: Limits = Limits {
        tiles: usize::MAX,
        required: usize::MAX,
    };
}

/// What can go wrong finding a circuit over roads.
#[derive(Debug, thiserror::Error)]
pub enum CircuitError {
    /// The region asks for more than the limits allow.
    #[error("{0}")]
    TooLarge(String),
    #[error("cannot read the routing archive")]
    Routing(#[from] arpentry_routing::Error),
}

/// A circuit found over roads, and what finding it cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Answered {
    /// The circuit as [`crate::feature`] writes it, with the profile and the reads among its
    /// properties.
    pub answer: Value,
    pub reads: Reads,
}

/// The circuit `request` asks for over the roads of `router`'s profile.
///
/// It reads the roads of the region's bounds and [`MARGIN`] around in one round, after one
/// for where they are in the archive when that is not at hand. The roads
/// of the request's classes are the circuit's to walk on, and those whose middle lies in the
/// region are the ones it covers.
///
/// # Errors
///
/// If the region is larger than `limits` allow, or the archive cannot be read.
pub async fn circuit<R: AsyncReadAt>(
    router: &Router<R>,
    request: &Request,
    limits: Limits,
) -> Result<Answered, CircuitError> {
    let bounds = grown(request.region.bounds(), MARGIN);
    let tiles = router.tiles_within(bounds);
    if tiles > limits.tiles {
        return Err(CircuitError::TooLarge(format!(
            "the region and its margin span {tiles} tiles of roads, more than {}",
            limits.tiles
        )));
    }
    let area = router.area(bounds).await?;
    let roads: Vec<Road> = area
        .edges
        .into_iter()
        .filter(|edge| request.classes.contains(&edge.class))
        .map(|edge| road(edge, request))
        .collect();
    let required = roads.iter().filter(|road| road.required).count();
    if required > limits.required {
        return Err(CircuitError::TooLarge(format!(
            "the region holds {required} roads, more than {}",
            limits.required
        )));
    }
    let circuit = solve(&roads, request.variant, request.start);
    let mut answer = crate::answer::feature(&roads, &circuit);
    let properties = &mut answer["properties"];
    properties["profile"] = router.profile().name().into();
    let classes: Vec<&str> = request.classes.iter().map(|class| class.name()).collect();
    properties["classes"] = classes.into();
    properties["rounds"] = area.reads.rounds.into();
    properties["waves"] = area.reads.waves.into();
    properties["reads"] = area.reads.reads.into();
    properties["bytes"] = area.reads.bytes.into();
    properties["hits"] = area.reads.hits.into();
    Ok(Answered {
        answer,
        reads: area.reads,
    })
}

/// A road of the archive as the solver takes it, required where its middle lies in the
/// region: the middle along its length, so that two regions side by side share no road.
fn road(edge: AreaEdge, request: &Request) -> Road {
    let shape: Vec<[f64; 2]> = edge.shape.iter().map(|p| [p.lon(), p.lat()]).collect();
    Road {
        tail: edge.tail,
        head: edge.head,
        forward: edge.forward,
        backward: edge.backward,
        length: f64::from(edge.length),
        required: request.region.contains(middle(&edge.shape)),
        shape,
        heights: edge.heights,
    }
}

/// The point half way along a line.
fn middle(line: &[Point]) -> [f64; 2] {
    let half = arpentry_routing::point::length(line) / 2.0;
    let mut along = 0.0;
    for pair in line.windows(2) {
        let length = pair[0].distance(pair[1]);
        if along + length >= half && length > 0.0 {
            let at = arpentry_routing::point::between(pair[0], pair[1], (half - along) / length);
            return [at.lon(), at.lat()];
        }
        along += length;
    }
    [line[0].lon(), line[0].lat()]
}

/// Bounds grown by some metres on every side.
fn grown([west, south, east, north]: [f64; 4], metres: f64) -> [f64; 4] {
    let dlat = metres / arpentry_routing::point::METRES_PER_DEGREE;
    let widest = south.abs().max(north.abs()).min(85.0).to_radians();
    let dlon = dlat / widest.cos();
    [
        (west - dlon).max(-180.0),
        (south - dlat).max(-90.0),
        (east + dlon).min(180.0),
        (north + dlat).min(90.0),
    ]
}
