//! The directed balance: the least time of extra traversals that leaves every junction
//! with as many ways in as out.
//!
//! A closed walk enters a junction as often as it leaves it. The required arcs enter some
//! junctions more often than they leave them, and leave others more often. Every surplus
//! has to be walked off to a deficit along some path, and the cheapest set of such paths is
//! a minimum-cost flow from the surpluses to the deficits over arcs without capacity. It is
//! found by successive shortest paths: Dijkstra over the residual network, its costs kept
//! non-negative by potentials, one augmenting path at a time. Each path saturates a surplus,
//! a deficit or the flow it cancels, so there are about as many as unbalanced junctions.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::network::{Network, index};

/// An arc of the residual network: its head, how much more it carries, its cost, and its
/// twin, the arc the other way that cancels it.
#[derive(Debug, Clone, Copy)]
struct Residual {
    to: u32,
    capacity: i64,
    cost: i64,
    twin: u32,
}

/// A flow problem over a network's arcs, with a source before every surplus and a sink after
/// every deficit.
#[derive(Debug)]
pub(crate) struct Flow {
    residuals: Vec<Residual>,
    /// The residual arcs out of each node, junctions first, then the source and the sink.
    out: Vec<Vec<u32>>,
    /// The residual arc each of the network's arcs became, where it is usable.
    of_arc: Vec<Option<u32>>,
    /// The potential of each node, less `lift`: what makes every residual cost non-negative.
    /// Only differences of potentials count, so what every node gains is added to `lift`
    /// instead, and a search costs what it touched rather than every node.
    potential: Vec<i64>,
    lift: i64,
    /// A search's distances and the arcs it came by, kept from one to the next: each resets
    /// only the nodes the last touched.
    distance: Vec<i64>,
    by: Vec<u32>,
    touched: Vec<u32>,
}

impl Flow {
    /// The cheapest extra traversals of `network`'s arcs where `usable` that balance
    /// `excess`: per junction, the times the required arcs enter it less the times they
    /// leave it.
    ///
    /// # Panics
    ///
    /// If the surpluses and deficits do not sum to zero.
    pub(crate) fn balance(
        network: &Network<'_>,
        usable: impl Fn(u32) -> bool,
        excess: &[i64],
    ) -> Self {
        assert_eq!(
            excess.iter().sum::<i64>(),
            0,
            "every arc enters where another leaves"
        );
        let n = network.junctions();
        let (source, sink) = (index(n), index(n + 1));
        let total: i64 = excess.iter().filter(|&&e| e > 0).sum();
        let mut flow = Flow {
            residuals: Vec::new(),
            out: vec![Vec::new(); n + 2],
            of_arc: vec![None; network.arcs.len()],
            potential: vec![0; n + 2],
            lift: 0,
            distance: vec![i64::MAX; n + 2],
            by: vec![u32::MAX; n + 2],
            touched: Vec::new(),
        };
        for (at, arc) in network.arcs.iter().enumerate() {
            if usable(index(at)) {
                let residual = flow.add(arc.from, arc.to, total, i64::from(arc.cost));
                flow.of_arc[at] = Some(residual);
            }
        }
        for (junction, &excess) in excess.iter().enumerate() {
            match excess.signum() {
                1 => _ = flow.add(source, index(junction), excess, 0),
                -1 => _ = flow.add(index(junction), sink, -excess, 0),
                _ => {}
            }
        }
        let mut left = total;
        while left > 0 {
            let Some(sent) = flow.augment(source, sink) else {
                break;
            };
            left -= sent;
        }
        flow
    }

    /// How many times each of the network's arcs is traversed more.
    pub(crate) fn traversals(&self) -> impl Iterator<Item = (u32, i64)> + '_ {
        self.of_arc
            .iter()
            .enumerate()
            .filter_map(|(arc, residual)| {
                let residual = (*residual)? as usize;
                let twin = self.residuals[residual].twin as usize;
                let carried = self.residuals[twin].capacity;
                (carried > 0).then_some((index(arc), carried))
            })
    }

    fn add(&mut self, from: u32, to: u32, capacity: i64, cost: i64) -> u32 {
        let at = index(self.residuals.len());
        self.residuals.push(Residual {
            to,
            capacity,
            cost,
            twin: at + 1,
        });
        self.residuals.push(Residual {
            to: from,
            capacity: 0,
            cost: -cost,
            twin: at,
        });
        self.out[from as usize].push(at);
        self.out[to as usize].push(at + 1);
        at
    }

    /// Sends as much as the cheapest path from the source to the sink carries, or `None`
    /// where the sink cannot be reached. The search stops at the sink: the surpluses and the
    /// deficits are near each other, and the network around them is not searched.
    fn augment(&mut self, source: u32, sink: u32) -> Option<i64> {
        for &node in &self.touched {
            self.distance[node as usize] = i64::MAX;
            self.by[node as usize] = u32::MAX;
        }
        self.touched.clear();
        let mut heap = BinaryHeap::new();
        self.distance[source as usize] = 0;
        self.touched.push(source);
        heap.push(Reverse((0i64, source)));
        while let Some(Reverse((reached, node))) = heap.pop() {
            if reached > self.distance[node as usize] {
                continue;
            }
            if node == sink {
                break;
            }
            for &at in &self.out[node as usize] {
                let residual = self.residuals[at as usize];
                if residual.capacity == 0 {
                    continue;
                }
                let reduced = residual.cost + self.potential[node as usize]
                    - self.potential[residual.to as usize];
                debug_assert!(
                    reduced >= 0,
                    "potentials keep every residual cost non-negative"
                );
                let further = reached + reduced;
                let to = residual.to as usize;
                if further < self.distance[to] {
                    if self.distance[to] == i64::MAX {
                        self.touched.push(residual.to);
                    }
                    self.distance[to] = further;
                    self.by[to] = at;
                    heap.push(Reverse((further, residual.to)));
                }
            }
        }
        let to_sink = self.distance[sink as usize];
        if to_sink == i64::MAX {
            return None;
        }
        // Every node gains the sink's distance, but one nearer, which gains its own: capped
        // so, the potentials keep every residual cost non-negative, the nodes the search did
        // not settle or reach included.
        self.lift += to_sink;
        for &node in &self.touched {
            let distance = self.distance[node as usize];
            if distance < to_sink {
                self.potential[node as usize] -= to_sink - distance;
            }
        }
        let (residuals, by) = (&mut self.residuals, &self.by);
        let mut sent = i64::MAX;
        let mut node = sink;
        while node != source {
            let at = by[node as usize] as usize;
            sent = sent.min(residuals[at].capacity);
            node = residuals[residuals[at].twin as usize].to;
        }
        let mut node = sink;
        while node != source {
            let at = by[node as usize] as usize;
            let twin = residuals[at].twin as usize;
            residuals[at].capacity -= sent;
            residuals[twin].capacity += sent;
            node = residuals[twin].to;
        }
        Some(sent)
    }

    /// Whether no residual arc has a negative cost under the potentials: the flow's
    /// certificate of being the cheapest, for no cycle of the residual network can then
    /// cost less than nothing.
    #[cfg(test)]
    pub(crate) fn is_optimal(&self) -> bool {
        self.out.iter().enumerate().all(|(node, out)| {
            out.iter().all(|&at| {
                let residual = self.residuals[at as usize];
                residual.capacity == 0
                    || residual.cost + self.potential[node] - self.potential[residual.to as usize]
                        >= 0
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Variant;
    use crate::tests::{random, road};

    #[test]
    fn a_one_way_street_is_walked_back_the_cheapest_way() {
        // A one-way street from 0 to 1, and two ways back: directly at 50, or through 2 at
        // 10 + 10.
        let roads = [
            road(0, 1, Some(10), None, true),
            road(1, 0, Some(50), None, false),
            road(1, 2, Some(10), None, false),
            road(2, 0, Some(10), None, false),
        ];
        let network = Network::new(&roads, Variant::Directed);
        // The required arc enters 1 once and leaves 0 once.
        let flow = Flow::balance(&network, |_| true, &[-1, 1, 0]);
        let mut walked: Vec<(u32, i64)> = flow.traversals().collect();
        walked.sort_unstable();
        assert_eq!(walked, [(2, 1), (3, 1)]);
        assert!(flow.is_optimal());
    }

    #[test]
    fn every_balance_is_the_cheapest() {
        for seed in 0..40 {
            let roads = random(seed, 12, 30);
            let network = Network::new(&roads, Variant::Directed);
            let kept = crate::reach::largest(&network);
            let usable = |arc: u32| {
                let arc = &network.arcs[arc as usize];
                kept[arc.from as usize] && kept[arc.to as usize]
            };
            let mut excess = vec![0i64; network.junctions()];
            for (at, arc) in network.arcs.iter().enumerate() {
                if usable(index(at)) && roads[arc.road as usize].required {
                    excess[arc.to as usize] += 1;
                    excess[arc.from as usize] -= 1;
                }
            }
            let flow = Flow::balance(&network, usable, &excess);
            assert!(flow.is_optimal(), "seed {seed}");
            for (arc, count) in flow.traversals() {
                excess[network.arcs[arc as usize].from as usize] -= count;
                excess[network.arcs[arc as usize].to as usize] += count;
            }
            assert!(excess.iter().all(|&e| e == 0), "seed {seed}: {excess:?}");
        }
    }
}
