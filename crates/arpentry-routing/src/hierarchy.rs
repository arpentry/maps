//! The customizable contraction hierarchy: the arcs contracting in the dissection's order
//! adds, and their weights for one profile.
//!
//! The arcs depend on the order alone. Contracting a vertex joins all its upward neighbours
//! to each other; that is the same as handing them to its lowest upward neighbour, its
//! parent in the elimination tree, whose own contraction joins them in turn. So the arcs
//! are built in one pass in rank order, with no witness search and no weights.
//!
//! The weights are a second pass, one per profile: every arc starts at the weight of the
//! edge it may stand for, then each lower triangle `v`, `u`, `w` -- `v` below both -- offers
//! the path through `v` to the arc `u`–`w`. Taken in rank order, an arc's triangles are all
//! settled before it is offered to anything above.
//!
//! [`Contracted`] holds the first pass with the graph and the order it was made from, and
//! [`Contracted::customize`] makes the second. What a profile's weights are written or
//! checked with is therefore always the graph, order and arcs they were computed over.

use crate::graph::{CLOSED, Graph};
use crate::order::Order;
use crate::profile::Profile;
use crate::search::{NO_PARENT, Record, Records, Via};

/// A graph contracted in a nested-dissection order: everything a build shares between
/// profiles.
#[derive(Debug)]
pub struct Contracted {
    graph: Graph,
    order: Order,
    hierarchy: Hierarchy,
}

impl Contracted {
    /// Orders the graph by nested dissection, then contracts it in that order. The order is
    /// nearly all of the time this takes.
    #[must_use]
    pub fn new(graph: Graph) -> Self {
        let order = Order::new(&graph);
        let hierarchy = Hierarchy::new(&graph, &order);
        Contracted {
            graph,
            order,
            hierarchy,
        }
    }

    #[must_use]
    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    #[must_use]
    pub fn order(&self) -> &Order {
        &self.order
    }

    #[must_use]
    pub fn hierarchy(&self) -> &Hierarchy {
        &self.hierarchy
    }

    /// The hierarchy with one profile's weights.
    ///
    /// # Panics
    ///
    /// If the graph holds 2^31 edges or more.
    #[must_use]
    pub fn customize(&self, profile: Profile) -> Customized<'_> {
        Customized {
            contracted: self,
            profile,
            metric: self.hierarchy.customize(&self.graph, &self.order, profile),
        }
    }
}

/// The arcs of the hierarchy, in rank space: each vertex's upward neighbours, ascending.
#[derive(Debug)]
pub struct Hierarchy {
    first: Vec<u32>,
    heads: Vec<u32>,
    parent: Vec<u32>,
}

impl Hierarchy {
    /// The arcs contracting `graph` in `order` makes.
    ///
    /// # Panics
    ///
    /// If the hierarchy would hold 2^32 arcs or more.
    fn new(graph: &Graph, order: &Order) -> Self {
        let n = graph.vertices();
        let mut upward: Vec<Vec<u32>> = vec![Vec::new(); n];
        for edge in graph.edges() {
            let (a, b) = (
                order.rank[edge.tail as usize],
                order.rank[edge.head as usize],
            );
            if a != b {
                upward[a.min(b) as usize].push(a.max(b));
            }
        }
        let mut parent = vec![NO_PARENT; n];
        for vertex in 0..n {
            let mut heads = std::mem::take(&mut upward[vertex]);
            heads.sort_unstable();
            heads.dedup();
            if let Some((&lowest, rest)) = heads.split_first() {
                parent[vertex] = lowest;
                let merged = union(&upward[lowest as usize], rest);
                upward[lowest as usize] = merged;
            }
            upward[vertex] = heads;
        }
        let mut first = Vec::with_capacity(n + 1);
        let mut heads = Vec::new();
        first.push(0);
        for vertex in upward {
            heads.extend(vertex);
            first.push(u32::try_from(heads.len()).expect("fewer than 2^32 arcs"));
        }
        Hierarchy {
            first,
            heads,
            parent,
        }
    }

    /// How many arcs the hierarchy holds.
    #[must_use]
    pub fn arcs(&self) -> usize {
        self.heads.len()
    }

    #[must_use]
    pub fn vertices(&self) -> usize {
        self.parent.len()
    }

    /// The parent of a vertex in the elimination tree, or [`NO_PARENT`] at a root: the value
    /// a [`Record`] carries.
    pub(crate) fn parent(&self, vertex: u32) -> u32 {
        self.parent[vertex as usize]
    }

    /// How many ancestors each vertex has in the elimination tree, by rank: how far a search
    /// from it climbs.
    #[must_use]
    pub fn depths(&self) -> Vec<u32> {
        // A parent outranks its child, so walking down from the top meets it first.
        let mut depths = vec![0u32; self.vertices()];
        for vertex in (0..self.vertices()).rev() {
            let parent = self.parent[vertex];
            if parent != NO_PARENT {
                depths[vertex] = depths[parent as usize] + 1;
            }
        }
        depths
    }

    /// The upward neighbours of a vertex, ascending, and the range of their arcs.
    #[must_use]
    pub fn heads(&self, vertex: u32) -> (&[u32], std::ops::Range<usize>) {
        let range = self.first[vertex as usize] as usize..self.first[vertex as usize + 1] as usize;
        (&self.heads[range.clone()], range)
    }

    /// The arc between two adjacent vertices, the lower first.
    pub(crate) fn arc(&self, lower: u32, upper: u32) -> usize {
        let (heads, range) = self.heads(lower);
        range.start
            + heads
                .binary_search(&upper)
                .expect("the arc of a triangle or an edge")
    }

    /// The weights of every arc for one profile, and how each unpacks.
    ///
    /// # Panics
    ///
    /// If the graph holds 2^31 edges or more.
    fn customize(&self, graph: &Graph, order: &Order, profile: Profile) -> Metric {
        let m = self.arcs();
        let mut metric = Metric {
            up: vec![CLOSED; m],
            down: vec![CLOSED; m],
            via_up: vec![Via::NONE; m],
            via_down: vec![Via::NONE; m],
            tight: Vec::new(),
        };
        for (index, edge) in graph.edges().iter().enumerate() {
            let index = u32::try_from(index).expect("fewer than 2^31 edges");
            let (a, b) = (
                order.rank[edge.tail as usize],
                order.rank[edge.head as usize],
            );
            if a == b {
                continue;
            }
            let weights = graph.weights(index, profile);
            let (lower, upper, up, down) = if a < b {
                (a, b, weights.forward, weights.backward)
            } else {
                (b, a, weights.backward, weights.forward)
            };
            let arc = self.arc(lower, upper);
            if up < metric.up[arc] {
                metric.up[arc] = up;
                metric.via_up[arc] = Via::edge(index);
            }
            if down < metric.down[arc] {
                metric.down[arc] = down;
                metric.via_down[arc] = Via::edge(index);
            }
        }
        for vertex in 0..u32::try_from(self.vertices()).expect("fewer than 2^32 vertices") {
            let (heads, range) = self.heads(vertex);
            for (i, &u) in heads.iter().enumerate() {
                let (u_to_v, v_to_u) = (metric.down[range.start + i], metric.up[range.start + i]);
                if u_to_v == CLOSED && v_to_u == CLOSED {
                    continue;
                }
                // The arcs of `u` hold every later head of `vertex`, ascending: walk them
                // side by side.
                let (u_heads, u_range) = self.heads(u);
                let mut k = 0;
                for (j, &w) in heads.iter().enumerate().skip(i + 1) {
                    while u_heads[k] < w {
                        k += 1;
                    }
                    let arc = u_range.start + k;
                    let vw = range.start + j;
                    // u → vertex → w, and w → vertex → u.
                    let up = u_to_v.saturating_add(metric.up[vw]);
                    if up < metric.up[arc] {
                        metric.up[arc] = up;
                        metric.via_up[arc] = Via::through(vertex);
                    }
                    let down = metric.down[vw].saturating_add(v_to_u);
                    if down < metric.down[arc] {
                        metric.down[arc] = down;
                        metric.via_down[arc] = Via::through(vertex);
                    }
                }
            }
        }
        metric.tight = self.tight(&metric);
        metric
    }

    /// Which way each arc is *tight*: [`UP`] where its weight up is the least any path
    /// from its lower end to its higher takes, [`DOWN`] likewise down.
    ///
    /// An arc's weight is the best path through vertices below both its ends, so it is an
    /// upper bound. The least weight between two adjacent vertices comes from a second
    /// pass, from the top down (Dibbelt, Strasser and Wagner's perfect customization): a
    /// shortest path from `v` to a higher neighbour `u` climbs first to some neighbour `w`
    /// of `v`, by an arc at its weight, and `w` and `u`, both above `v`, are adjacent, with
    /// their least weight known already.
    fn tight(&self, metric: &Metric) -> Vec<u8> {
        let (mut up, mut down) = (metric.up.clone(), metric.down.clone());
        for vertex in (0..u32::try_from(self.vertices()).expect("fewer than 2^32 vertices")).rev() {
            let (heads, range) = self.heads(vertex);
            for (i, &u) in heads.iter().enumerate() {
                let (u_heads, u_range) = self.heads(u);
                let vu = range.start + i;
                let mut k = 0;
                for (j, &w) in heads.iter().enumerate().skip(i + 1) {
                    while u_heads[k] < w {
                        k += 1;
                    }
                    let (vw, uw) = (range.start + j, u_range.start + k);
                    // vertex → w → u, and vertex → u → w.
                    up[vu] = up[vu].min(metric.up[vw].saturating_add(down[uw]));
                    up[vw] = up[vw].min(metric.up[vu].saturating_add(up[uw]));
                    // u → w → vertex, and w → u → vertex.
                    down[vu] = down[vu].min(up[uw].saturating_add(metric.down[vw]));
                    down[vw] = down[vw].min(down[uw].saturating_add(metric.down[vu]));
                }
            }
        }
        (0..self.arcs())
            .map(|arc| {
                let tight = |weight: u32, least: u32| weight != CLOSED && weight == least;
                (u8::from(tight(metric.up[arc], up[arc])) * UP)
                    | (u8::from(tight(metric.down[arc], down[arc])) * DOWN)
            })
            .collect()
    }
}

/// The way up an arc, from its lower end to its higher, as a bit of a set of ways.
pub(crate) const UP: u8 = 1;
/// The way down an arc, from its higher end to its lower.
pub(crate) const DOWN: u8 = 2;

/// The weights of the hierarchy's arcs for one profile.
#[derive(Debug)]
pub(crate) struct Metric {
    /// From the lower end up to the higher, in milliseconds.
    pub up: Vec<u32>,
    /// From the higher end down to the lower.
    pub down: Vec<u32>,
    /// What each arc stands for, in each direction: the middle vertex of the triangle that
    /// gave its weight, or an edge of the graph.
    pub via_up: Vec<Via>,
    pub via_down: Vec<Via>,
    /// Which way each arc is tight, [`UP`], [`DOWN`] or both: its weight that way is the
    /// least between its ends. Every arc of a shortest path is tight the way the path
    /// takes it, and so is everything it unpacks into.
    pub tight: Vec<u8>,
}

/// A contracted graph with one profile's weights: the whole hierarchy, in memory, and what
/// an archive of the profile is written from.
#[derive(Debug)]
pub struct Customized<'a> {
    pub(crate) contracted: &'a Contracted,
    pub(crate) profile: Profile,
    pub(crate) metric: Metric,
}

impl Customized<'_> {
    #[must_use]
    pub fn profile(&self) -> Profile {
        self.profile
    }
}

impl Records for Customized<'_> {
    fn record(&self, vertex: u32) -> Option<Record<'_>> {
        let hierarchy = &self.contracted.hierarchy;
        let (heads, range) = hierarchy.heads(vertex);
        Some(Record {
            parent: hierarchy.parent(vertex),
            heads,
            up: &self.metric.up[range.clone()],
            down: &self.metric.down[range.clone()],
            via_up: &self.metric.via_up[range.clone()],
            via_down: &self.metric.via_down[range],
            source: 0,
        })
    }
}

/// The sorted union of two ascending lists.
fn union(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut merged = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => {
                merged.push(a[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                merged.push(b[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                merged.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    merged.extend_from_slice(&a[i..]);
    merged.extend_from_slice(&b[j..]);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::next;
    use crate::dijkstra;
    use crate::graph::Direction;
    use crate::graph::tests::grid;
    use crate::search::{Seed, Unpacking, search};

    #[test]
    fn the_hierarchy_agrees_with_dijkstra_and_unpacks_into_edges() {
        let contracted = Contracted::new(grid(30));
        let (graph, order) = (contracted.graph(), contracted.order());
        let mut state = 7;
        for profile in Profile::ALL {
            let customized = contracted.customize(profile);
            let adjacency = graph.adjacency(profile, Direction::Forward);
            for _ in 0..200 {
                let s = next(&mut state) % 900;
                let t = next(&mut state) % 900;
                let expected =
                    dijkstra::shortest(&adjacency, graph.vertices(), &[(s, 0)], &[(t, 0)]);
                let found = search(
                    &customized,
                    &[Seed {
                        vertex: order.rank[s as usize],
                        weight: 0,
                    }],
                    &[Seed {
                        vertex: order.rank[t as usize],
                        weight: 0,
                    }],
                )
                .unwrap();
                assert_eq!(found.as_ref().map(|found| found.weight), expected);
                let found = found.unwrap();
                let mut unpacking = Unpacking::new(&found.vertices);
                assert!(unpacking.expand(&customized, |_, step| step).is_empty());
                let mut at = s;
                let mut total = 0u64;
                for step in unpacking.edges() {
                    let edge = graph.edges()[step.edge as usize];
                    let weights = graph.weights(step.edge, profile);
                    let (next, weight) = if edge.tail == at {
                        (edge.head, weights.forward)
                    } else {
                        (edge.tail, weights.backward)
                    };
                    assert!(edge.tail == at || edge.head == at, "a connected path");
                    total += u64::from(weight);
                    at = next;
                }
                assert_eq!((at, total), (t, found.weight));
            }
        }
    }
}
