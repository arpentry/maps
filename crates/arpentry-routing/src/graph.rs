//! The road graph: junctions joined by edges that carry their geometry and a travel time per
//! profile.
//!
//! A vertex is a junction or the end of a way; the nodes between are only the shape of an
//! edge, as `GraphHopper`'s pillar nodes are. That keeps the graph a tenth of the size of the
//! nodes a PBF file holds, and it is the graph every later stage -- the order, the hierarchy
//! and the reference search -- is stated over.

use crate::point::{self, Point};
use crate::profile::{Class, Profile, Speeds};

/// The weight of a way a profile may not take. Sums saturate at it, so a path through a
/// closed edge is never shorter than an open one.
pub const CLOSED: u32 = u32::MAX;

/// Which way a search follows the edges: as travelled, out from where a route starts, or
/// against, back from where it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
}

/// An edge between two junctions, as drawn: from `tail` to `head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edge {
    pub tail: u32,
    pub head: u32,
}

/// The travel time of an edge in each direction, in milliseconds, or [`CLOSED`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Weights {
    pub forward: u32,
    pub backward: u32,
}

/// An edge as the importer hands it over: its ends, its shape including both ends, and the
/// speeds each profile is allowed on it on the flat.
#[derive(Debug, Clone)]
pub struct Way {
    pub tail: u32,
    pub head: u32,
    pub shape: Vec<Point>,
    /// The elevation of each point of the shape, in metres; empty where the ground is not
    /// known.
    pub heights: Vec<f32>,
    /// The edge from tail to head as stretches of known length and climb, which its travel
    /// times are summed over; empty for an edge taken to be flat.
    pub stretches: Vec<Stretch>,
    pub speeds: [Speeds; 3],
    pub class: Class,
}

/// A piece of an edge: how long it is, and how much it climbs from tail to head, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stretch {
    pub length: f64,
    pub rise: f64,
}

#[derive(Debug)]
pub struct Graph {
    points: Vec<Point>,
    edges: Vec<Edge>,
    /// Where each edge's shape starts in `shapes`: the planet's roads hold more points
    /// than four bytes count.
    shape_start: Vec<u64>,
    shapes: Vec<Point>,
    /// The elevation of every shape point, not a number where unknown.
    heights: Vec<f32>,
    lengths: Vec<f32>,
    weights: Vec<[Weights; 3]>,
    classes: Vec<Class>,
    /// Per profile, the network each vertex is on ([`Graph::network`]), [`NO_NETWORK`] for
    /// a vertex on none, and how many networks there are.
    networks: [(Vec<u32>, usize); 3],
}

/// The network of a vertex no route may start or end at.
const NO_NETWORK: u32 = u32::MAX;

/// How many junctions a strongly connected part of a profile's roads holds to be a network
/// of its own beside the largest: an island's roads do, a continent's do, and a car park
/// that a mistake in the data cut off does not. `GraphHopper` draws the line at the same
/// number, of edges (`prepare.min_network_size`).
const NETWORK: usize = 200;

impl Graph {
    /// A graph over junctions at `points`, joined by `ways`.
    ///
    /// # Panics
    ///
    /// If a way names a junction past `points`.
    #[must_use]
    pub fn new(points: Vec<Point>, ways: Vec<Way>) -> Self {
        let mut edges = Vec::with_capacity(ways.len());
        let mut shape_start = Vec::with_capacity(ways.len() + 1);
        let mut shapes = Vec::new();
        let mut heights = Vec::new();
        let mut lengths = Vec::with_capacity(ways.len());
        let weights = weights(&ways);
        let mut classes = Vec::with_capacity(ways.len());
        for way in ways {
            classes.push(way.class);
            assert!((way.tail as usize) < points.len() && (way.head as usize) < points.len());
            let length = point::length(&way.shape);
            edges.push(Edge {
                tail: way.tail,
                head: way.head,
            });
            shape_start.push(shapes.len() as u64);
            shapes.extend_from_slice(&way.shape);
            if way.heights.len() == way.shape.len() {
                heights.extend_from_slice(&way.heights);
            } else {
                heights.extend(std::iter::repeat_n(f32::NAN, way.shape.len()));
            }
            #[expect(clippy::cast_possible_truncation, reason = "a length in metres")]
            lengths.push(length as f32);
        }
        shape_start.push(shapes.len() as u64);
        let mut graph = Graph {
            points,
            edges,
            shape_start,
            shapes,
            heights,
            lengths,
            weights,
            classes,
            networks: Default::default(),
        };
        graph.networks = Profile::ALL.map(|profile| networks(&graph, profile));
        graph
    }

    #[must_use]
    pub fn vertices(&self) -> usize {
        self.points.len()
    }

    #[must_use]
    pub fn edges(&self) -> &[Edge] {
        &self.edges
    }

    #[must_use]
    pub fn point(&self, vertex: u32) -> Point {
        self.points[vertex as usize]
    }

    #[must_use]
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// Where an edge's points lie among all the shapes'.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "an offset into a vector that is in memory"
    )]
    fn points_of(&self, edge: usize) -> std::ops::Range<usize> {
        self.shape_start[edge] as usize..self.shape_start[edge + 1] as usize
    }

    /// The shape of an edge from its tail to its head, both included.
    #[must_use]
    pub fn shape(&self, edge: u32) -> &[Point] {
        let edge = edge as usize;
        &self.shapes[self.points_of(edge)]
    }

    /// The elevation of each point of an edge's shape, in metres, not a number where the
    /// ground is not known.
    #[must_use]
    pub fn heights(&self, edge: u32) -> &[f32] {
        let edge = edge as usize;
        &self.heights[self.points_of(edge)]
    }

    /// The length of an edge in metres.
    #[must_use]
    pub fn length(&self, edge: u32) -> f32 {
        self.lengths[edge as usize]
    }

    /// What kind of road an edge is.
    #[must_use]
    pub fn class(&self, edge: u32) -> Class {
        self.classes[edge as usize]
    }

    #[must_use]
    pub fn weights(&self, edge: u32, profile: Profile) -> Weights {
        self.weights[edge as usize][profile.index()]
    }

    /// The network of `profile` that `vertex` is on, or `None` where no route may start or
    /// end at it.
    ///
    /// A network is a part of the profile's roads in which every vertex reaches every
    /// other, so two vertices of one network have a route each way. The largest such part
    /// is a network, and so is every other of at least [`NETWORK`] vertices: a continent
    /// across an ocean, an island no bridge reaches. What is smaller -- a private estate,
    /// a street the extract's border cut off -- stays in the graph and is never snapped
    /// to: a route from there would go nowhere, where one from the road beside it does.
    #[must_use]
    pub fn network(&self, vertex: u32, profile: Profile) -> Option<u32> {
        let network = self.networks[profile.index()].0[vertex as usize];
        (network != NO_NETWORK).then_some(network)
    }

    /// How many networks `profile` has: one for an extract of a country, or nearly, and
    /// for the planet one for each landmass and island its roads do not leave.
    #[must_use]
    pub fn networks(&self, profile: Profile) -> usize {
        self.networks[profile.index()].1
    }

    /// Whether a route for `profile` may start or end on `edge`: the profile may take it,
    /// and both its ends are on a network of the profile.
    #[must_use]
    pub fn is_snappable(&self, edge: u32, profile: Profile) -> bool {
        let weights = self.weights(edge, profile);
        let Edge { tail, head } = self.edges[edge as usize];
        (weights.forward != CLOSED || weights.backward != CLOSED)
            && self.network(tail, profile).is_some()
            && self.network(head, profile).is_some()
    }

    /// The arcs a search in `direction` follows out of each vertex for a profile: the edges
    /// it may take, as travelled or reversed.
    ///
    /// # Panics
    ///
    /// If the graph holds 2^32 edges or more.
    #[must_use]
    pub fn adjacency(&self, profile: Profile, direction: Direction) -> Adjacency {
        let mut arcs: Vec<(u32, u32, u32, u32)> = Vec::with_capacity(self.edges.len() * 2);
        for (index, edge) in self.edges.iter().enumerate() {
            let index = u32::try_from(index).expect("fewer than 2^32 edges");
            let Weights { forward, backward } = self.weights(index, profile);
            let (forward, backward) = match direction {
                Direction::Forward => (forward, backward),
                Direction::Backward => (backward, forward),
            };
            if forward != CLOSED {
                arcs.push((edge.tail, edge.head, forward, index));
            }
            if backward != CLOSED && edge.tail != edge.head {
                arcs.push((edge.head, edge.tail, backward, index));
            }
        }
        arcs.sort_unstable_by_key(|arc| arc.0);
        let mut first = vec![0u32; self.vertices() + 1];
        for arc in &arcs {
            first[arc.0 as usize + 1] += 1;
        }
        for vertex in 0..self.vertices() {
            first[vertex + 1] += first[vertex];
        }
        Adjacency {
            first,
            arcs: arcs
                .into_iter()
                .map(|(_, head, weight, edge)| Arc { head, weight, edge })
                .collect(),
        }
    }
}

/// The travel times of one way for each profile, over its stretches, or its length taken
/// flat where it has none.
fn way_weights(way: &Way) -> [Weights; 3] {
    let flat = [Stretch {
        length: point::length(&way.shape),
        rise: 0.0,
    }];
    let stretches = if way.stretches.is_empty() {
        &flat[..]
    } else {
        &way.stretches[..]
    };
    Profile::ALL.map(|profile| {
        let speeds = way.speeds[profile.index()];
        Weights {
            forward: travel_time(profile, speeds.forward, stretches, 1.0),
            backward: travel_time(profile, speeds.backward, stretches, -1.0),
        }
    })
}

/// The travel times of every way. Each 20 m stretch is timed for each profile and
/// direction, a cyclist's by a search for the speed their power holds: the build does it
/// on every core, where it was most of the import's time on one.
#[cfg(feature = "build")]
fn weights(ways: &[Way]) -> Vec<[Weights; 3]> {
    use rayon::prelude::*;
    ways.par_iter().map(way_weights).collect()
}

#[cfg(not(feature = "build"))]
fn weights(ways: &[Way]) -> Vec<[Weights; 3]> {
    ways.iter().map(way_weights).collect()
}

/// One way out of a vertex.
#[derive(Debug, Clone, Copy)]
pub struct Arc {
    pub head: u32,
    pub weight: u32,
    pub edge: u32,
}

/// The ways out of every vertex, for one profile.
#[derive(Debug)]
pub struct Adjacency {
    first: Vec<u32>,
    arcs: Vec<Arc>,
}

impl Adjacency {
    #[must_use]
    pub fn arcs(&self, vertex: u32) -> &[Arc] {
        &self.arcs[self.first[vertex as usize] as usize..self.first[vertex as usize + 1] as usize]
    }
}

/// Milliseconds to cover an edge's stretches at a flat `speed` km/h, climbing as they rise
/// times `direction` (one way, or the other), or [`CLOSED`] at speed zero.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped below CLOSED first"
)]
fn travel_time(profile: Profile, speed: u8, stretches: &[Stretch], direction: f64) -> u32 {
    if speed == 0 {
        return CLOSED;
    }
    let seconds: f64 = stretches
        .iter()
        .map(|stretch| profile.duration(speed, stretch.length, stretch.rise * direction))
        .sum();
    (seconds * 1000.0).ceil().min(f64::from(CLOSED - 1)) as u32
}

/// The network each vertex is on for a profile, [`NO_NETWORK`] for one on none, and how
/// many networks there are: the strongly connected components of the profile's roads, by
/// Kosaraju's two passes, each a depth-first search kept on an explicit stack, of which
/// the largest and every one of at least [`NETWORK`] vertices is a network.
fn networks(graph: &Graph, profile: Profile) -> (Vec<u32>, usize) {
    let forward = graph.adjacency(profile, Direction::Forward);
    let backward = graph.adjacency(profile, Direction::Backward);
    let n = graph.vertices();

    let mut finished = Vec::with_capacity(n);
    let mut visited = vec![false; n];
    let mut stack: Vec<(u32, usize)> = Vec::new();
    for start in 0..n {
        if visited[start] {
            continue;
        }
        visited[start] = true;
        stack.push((u32::try_from(start).expect("fewer than 2^32 vertices"), 0));
        while let Some((vertex, next)) = stack.last_mut() {
            let arcs = forward.arcs(*vertex);
            if let Some(arc) = arcs.get(*next) {
                *next += 1;
                let head = arc.head as usize;
                if !visited[head] {
                    visited[head] = true;
                    stack.push((arc.head, 0));
                }
            } else {
                finished.push(*vertex);
                stack.pop();
            }
        }
    }

    let mut component = vec![u32::MAX; n];
    let mut sizes: Vec<usize> = Vec::new();
    let mut pending = Vec::new();
    for &root in finished.iter().rev() {
        if component[root as usize] != u32::MAX {
            continue;
        }
        let id = u32::try_from(sizes.len()).expect("fewer than 2^32 components");
        let mut size = 0;
        component[root as usize] = id;
        pending.push(root);
        while let Some(vertex) = pending.pop() {
            size += 1;
            for arc in backward.arcs(vertex) {
                if component[arc.head as usize] == u32::MAX {
                    component[arc.head as usize] = id;
                    pending.push(arc.head);
                }
            }
        }
        sizes.push(size);
    }
    let largest = (0..sizes.len()).max_by_key(|&id| sizes[id]);
    let is_network = |id: usize| Some(id) == largest || sizes[id] >= NETWORK;
    for id in &mut component {
        if !is_network(*id as usize) {
            *id = NO_NETWORK;
        }
    }
    let count = (0..sizes.len()).filter(|&id| is_network(id)).count();
    (component, count)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A grid of `side` by `side` junctions 100 m apart, every street two-way for every
    /// profile, with one one-way street for cars along the bottom row.
    pub(crate) fn grid(side: u32) -> Graph {
        islands(&[side])
    }

    /// Grids as [`grid`] lays one, each of the side given and half a degree east of the
    /// last, with no road from one to another: islands. The vertices of one come after
    /// those of the one before, row by row from its south-west corner.
    pub(crate) fn islands(sides: &[u32]) -> Graph {
        let open = Speeds {
            forward: 30,
            backward: 30,
        };
        let oneway = Speeds {
            forward: 30,
            backward: 0,
        };
        let (mut points, mut ways) = (Vec::new(), Vec::new());
        let mut west = 7.0;
        for &side in sides {
            let first = u32::try_from(points.len()).unwrap();
            for y in 0..side {
                for x in 0..side {
                    points.push(Point::from_degrees(
                        west + f64::from(x) * 0.0013,
                        46.0 + f64::from(y) * 0.0009,
                    ));
                }
            }
            let id = |x: u32, y: u32| first + y * side + x;
            for y in 0..side {
                for x in 0..side {
                    for (dx, dy) in [(1, 0), (0, 1)] {
                        let (nx, ny) = (x + dx, y + dy);
                        if nx < side && ny < side {
                            let (tail, head) = (id(x, y), id(nx, ny));
                            let car = if y == 0 && dy == 0 { oneway } else { open };
                            ways.push(Way {
                                tail,
                                head,
                                shape: vec![points[tail as usize], points[head as usize]],
                                heights: Vec::new(),
                                stretches: Vec::new(),
                                speeds: [car, open, open],
                                class: Class::Local,
                            });
                        }
                    }
                }
            }
            west += 0.5;
        }
        Graph::new(points, ways)
    }

    #[test]
    fn a_grid_is_one_network() {
        let graph = grid(5);
        let network = graph.network(0, Profile::Car);
        assert!(network.is_some(), "the largest, however small");
        assert!((0..25).all(|vertex| graph.network(vertex, Profile::Car) == network));
    }

    #[test]
    fn every_part_large_enough_is_a_network_of_its_own() {
        // Two islands of 256 and 225 junctions, and an islet of 9: the first vertex of
        // each is 0, 256 and 481.
        let graph = islands(&[16, 15, 3]);
        for profile in Profile::ALL {
            let (large, small) = (graph.network(0, profile), graph.network(256, profile));
            assert!(large.is_some() && small.is_some() && large != small);
            assert!((0..256).all(|vertex| graph.network(vertex, profile) == large));
            assert!((256..481).all(|vertex| graph.network(vertex, profile) == small));
            assert!((481..490).all(|vertex| graph.network(vertex, profile).is_none()));
            assert_eq!(graph.networks(profile), 2);
        }
        // An edge of the islet is no place for a route to start; one of an island is.
        let edges = u32::try_from(graph.edges().len()).unwrap();
        assert!(graph.is_snappable(0, Profile::Car));
        assert!(!graph.is_snappable(edges - 1, Profile::Car));
    }

    #[test]
    fn a_closed_edge_weighs_nothing_a_route_could_take() {
        let flat = [Stretch {
            length: 1000.0,
            rise: 0.0,
        }];
        assert_eq!(travel_time(Profile::Car, 0, &flat, 1.0), CLOSED);
        assert_eq!(travel_time(Profile::Car, 36, &flat, 1.0), 100_000);
    }
}
