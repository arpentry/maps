//! Dijkstra's algorithm on the graph itself: slow, obvious, and the reference every answer
//! of the hierarchy is checked against.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::graph::{Adjacency, CLOSED};

/// The least weight from any source to any target, each seed a vertex and what it costs to
/// get there from the real start (or from there to the real end), or `None` if no path is
/// open. `vertices` is the size of the graph `adjacency` is over.
///
/// The weight is a sum of edges, in more bits than an edge's: see
/// [`Found`](crate::search::Found).
#[must_use]
pub fn shortest(
    adjacency: &Adjacency,
    vertices: usize,
    sources: &[(u32, u32)],
    targets: &[(u32, u32)],
) -> Option<u64> {
    /// The weight of a vertex no path has reached yet: more than any sum of edges.
    const UNREACHED: u64 = u64::MAX;
    let open = |seeds: &[(u32, u32)]| {
        let mut least = vec![UNREACHED; vertices];
        for &(vertex, weight) in seeds.iter().filter(|seed| seed.1 != CLOSED) {
            least[vertex as usize] = least[vertex as usize].min(u64::from(weight));
        }
        least
    };
    let end = open(targets);
    let mut best_known = open(sources);
    let mut settled = vec![false; vertices];
    let mut queue: BinaryHeap<_> = sources
        .iter()
        .map(|&(vertex, _)| Reverse((best_known[vertex as usize], vertex)))
        .filter(|Reverse((weight, _))| *weight != UNREACHED)
        .collect();
    let mut best = UNREACHED;
    while let Some(Reverse((weight, vertex))) = queue.pop() {
        if weight >= best {
            break;
        }
        if std::mem::replace(&mut settled[vertex as usize], true) {
            continue;
        }
        best = best.min(weight.saturating_add(end[vertex as usize]));
        for arc in adjacency
            .arcs(vertex)
            .iter()
            .filter(|arc| arc.weight != CLOSED)
        {
            let candidate = weight + u64::from(arc.weight);
            if candidate < best_known[arc.head as usize] {
                best_known[arc.head as usize] = candidate;
                queue.push(Reverse((candidate, arc.head)));
            }
        }
    }
    (best < UNREACHED).then_some(best)
}
