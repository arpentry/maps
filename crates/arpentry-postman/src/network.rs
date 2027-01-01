//! The roads a circuit is found over, as the solver walks them: junctions numbered from
//! zero, and the ways a road may be traversed.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::fmt;
use std::str::FromStr;

use crate::region::Position;

/// Which roads a circuit must cover, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Variant {
    /// Every way a road may be travelled, once at least: a two-way road twice, once in each
    /// direction, and a one-way road once, the way it goes. Exact.
    #[default]
    Directed,
    /// Every road once at least, in either direction, one-way or not: a one-way road may be
    /// travelled against its direction. The pairing of dead ends is a heuristic.
    Undirected,
}

impl Variant {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Variant::Directed => "directed",
            Variant::Undirected => "undirected",
        }
    }
}

impl fmt::Display for Variant {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

impl FromStr for Variant {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        [Variant::Directed, Variant::Undirected]
            .into_iter()
            .find(|variant| variant.name() == name)
            .ok_or_else(|| format!("no variant is called {name}: directed or undirected"))
    }
}

/// A road: an edge between two junctions, which a circuit may travel, and may be required
/// to.
#[derive(Debug, Clone, PartialEq)]
pub struct Road {
    /// Its ends, by any numbering in which the same junction has the same number.
    pub tail: u32,
    pub head: u32,
    /// Milliseconds from tail to head, `None` where the road may not be travelled that way.
    pub forward: Option<u32>,
    /// Milliseconds from head to tail, `None` where the road may not be travelled that way.
    pub backward: Option<u32>,
    /// Metres.
    pub length: f64,
    /// Whether the circuit must cover it, or may only use it to get between those it must.
    pub required: bool,
    /// From tail to head, both included, at least two positions.
    pub shape: Vec<Position>,
    /// The elevation of each position of the shape in metres, not a number where unknown.
    pub heights: Vec<f32>,
}

impl Road {
    /// Milliseconds to travel the road one way or the other, whether or not it may be
    /// travelled that way: against a one-way road, it is the time the other way.
    pub(crate) fn time(&self, forward: bool) -> u32 {
        let (along, against) = if forward {
            (self.forward, self.backward)
        } else {
            (self.backward, self.forward)
        };
        along.or(against).unwrap_or(0)
    }

    /// Whether the road may be travelled this way.
    pub(crate) fn allows(&self, forward: bool) -> bool {
        if forward {
            self.forward.is_some()
        } else {
            self.backward.is_some()
        }
    }
}

/// A way to traverse a road: from one junction to the other, at a cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Arc {
    pub from: u32,
    pub to: u32,
    pub cost: u32,
    pub road: u32,
    /// Whether it goes from the road's tail to its head.
    pub forward: bool,
}

/// The roads with their junctions numbered from zero, and every way the variant lets a
/// circuit traverse them, out of each junction.
///
/// Directed, a road is an arc each way it may be travelled, at its time that way. Undirected,
/// it is an arc each way, both at the mean of its times: a circuit and the same circuit
/// walked backwards are the same circuit, and cost that mean on average.
#[derive(Debug)]
pub(crate) struct Network<'a> {
    pub roads: &'a [Road],
    pub variant: Variant,
    /// Each road's tail and head, numbered from zero.
    pub ends: Vec<[u32; 2]>,
    /// Where each junction is.
    pub positions: Vec<Position>,
    pub arcs: Vec<Arc>,
    /// The arcs out of each junction: `out[first[v]..first[v + 1]]`.
    first: Vec<u32>,
    out: Vec<u32>,
}

impl<'a> Network<'a> {
    /// # Panics
    ///
    /// If a road's shape has fewer than two positions, or there are 2^32 roads or more.
    pub(crate) fn new(roads: &'a [Road], variant: Variant) -> Self {
        let mut numbers: Vec<u32> = roads
            .iter()
            .flat_map(|road| [road.tail, road.head])
            .collect();
        numbers.sort_unstable();
        numbers.dedup();
        let number = |junction: u32| index(numbers.binary_search(&junction).expect("named"));
        let mut positions = vec![[0.0; 2]; numbers.len()];
        let mut ends = Vec::with_capacity(roads.len());
        let mut arcs = Vec::with_capacity(roads.len() * 2);
        for (at, road) in roads.iter().enumerate() {
            assert!(road.shape.len() >= 2, "a road's shape has both its ends");
            let (tail, head) = (number(road.tail), number(road.head));
            positions[tail as usize] = road.shape[0];
            positions[head as usize] = road.shape[road.shape.len() - 1];
            ends.push([tail, head]);
            let number = index(at);
            let mut push = |forward: bool, cost: u32| {
                let (from, to) = if forward { (tail, head) } else { (head, tail) };
                arcs.push(Arc {
                    from,
                    to,
                    cost,
                    road: number,
                    forward,
                });
            };
            match variant {
                Variant::Directed => {
                    if let Some(time) = road.forward {
                        push(true, time);
                    }
                    if let Some(time) = road.backward {
                        push(false, time);
                    }
                }
                Variant::Undirected => {
                    let mean = u32::midpoint(road.time(true), road.time(false));
                    push(true, mean);
                    push(false, mean);
                }
            }
        }
        let mut first = vec![0u32; numbers.len() + 1];
        for arc in &arcs {
            first[arc.from as usize + 1] += 1;
        }
        for vertex in 0..numbers.len() {
            first[vertex + 1] += first[vertex];
        }
        let mut next = first.clone();
        let mut out = vec![0u32; arcs.len()];
        for (at, arc) in arcs.iter().enumerate() {
            out[next[arc.from as usize] as usize] = index(at);
            next[arc.from as usize] += 1;
        }
        Network {
            roads,
            variant,
            ends,
            positions,
            arcs,
            first,
            out,
        }
    }

    pub(crate) fn junctions(&self) -> usize {
        self.positions.len()
    }

    /// The numbers of the arcs out of a junction.
    pub(crate) fn out(&self, junction: u32) -> &[u32] {
        let junction = junction as usize;
        &self.out[self.first[junction] as usize..self.first[junction + 1] as usize]
    }

    /// The direction a road leaves a junction in, as a bearing in radians: from the end of
    /// the road at that junction towards the next distinct position of its shape.
    #[expect(
        clippy::float_cmp,
        reason = "a shape repeats a position as the very same values"
    )]
    pub(crate) fn bearing(&self, road: u32, at_tail: bool) -> f64 {
        let shape = &self.roads[road as usize].shape;
        let (from, to) = if at_tail {
            let from = shape[0];
            (from, shape.iter().find(|&&to| to != from))
        } else {
            let from = shape[shape.len() - 1];
            (from, shape.iter().rev().find(|&&to| to != from))
        };
        let to = to.copied().unwrap_or(from);
        let scale = from[1].to_radians().cos();
        (to[1] - from[1]).atan2((to[0] - from[0]) * scale)
    }
}

/// A number for something counted in a `Vec`: fewer than 2^32 of them.
pub(crate) fn index(at: usize) -> u32 {
    u32::try_from(at).expect("fewer than 2^32 roads and junctions")
}

/// No arc: where a search started.
const NONE: u32 = u32::MAX;

/// A Dijkstra search over a network's arcs, reused from one search to the next: each one
/// resets only what the last touched.
#[derive(Debug)]
pub(crate) struct Search {
    distance: Vec<u64>,
    /// The arc each junction was reached by, or [`NONE`].
    by: Vec<u32>,
    settled: Vec<bool>,
    touched: Vec<u32>,
    heap: BinaryHeap<Reverse<(u64, u32)>>,
}

impl Search {
    pub(crate) fn new(junctions: usize) -> Self {
        Search {
            distance: vec![u64::MAX; junctions],
            by: vec![NONE; junctions],
            settled: vec![false; junctions],
            touched: Vec::new(),
            heap: BinaryHeap::new(),
        }
    }

    /// Searches out from `sources` over the arcs `usable` allows, handing each junction to
    /// `settle` as it is settled, nearest first, with its distance, until `settle` says to
    /// stop or nothing is left.
    pub(crate) fn run(
        &mut self,
        network: &Network<'_>,
        sources: &[u32],
        usable: impl Fn(&Arc) -> bool,
        mut settle: impl FnMut(u32, u64) -> bool,
    ) {
        for &junction in &self.touched {
            let junction = junction as usize;
            self.distance[junction] = u64::MAX;
            self.by[junction] = NONE;
            self.settled[junction] = false;
        }
        self.touched.clear();
        self.heap.clear();
        for &source in sources {
            if self.distance[source as usize] != 0 {
                self.distance[source as usize] = 0;
                self.touched.push(source);
                self.heap.push(Reverse((0, source)));
            }
        }
        while let Some(Reverse((distance, junction))) = self.heap.pop() {
            if self.settled[junction as usize] {
                continue;
            }
            self.settled[junction as usize] = true;
            if settle(junction, distance) {
                return;
            }
            for &at in network.out(junction) {
                let arc = &network.arcs[at as usize];
                if !usable(arc) {
                    continue;
                }
                let to = arc.to as usize;
                let reached = distance + u64::from(arc.cost);
                if reached < self.distance[to] {
                    if self.distance[to] == u64::MAX {
                        self.touched.push(arc.to);
                    }
                    self.distance[to] = reached;
                    self.by[to] = at;
                    self.heap.push(Reverse((reached, arc.to)));
                }
            }
        }
    }

    /// The arcs of the shortest path found to a junction the last search settled, in order.
    pub(crate) fn path(&self, network: &Network<'_>, to: u32) -> Vec<u32> {
        let mut arcs = Vec::new();
        let mut at = to;
        while self.by[at as usize] != NONE {
            let arc = self.by[at as usize];
            arcs.push(arc);
            at = network.arcs[arc as usize].from;
        }
        arcs.reverse();
        arcs
    }
}
