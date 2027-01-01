//! Where a circuit can go: the junctions any of which reaches any other over the roads it
//! may use.
//!
//! A closed walk stays within one strongly connected component of the arcs it may traverse.
//! The region's roads are cut out of a larger network, so a few may be cut off -- a one-way
//! street whose way back leaves the margin, a path whose only link is a class left out --
//! and a circuit covers what it can: the component holding the most required road.

use crate::network::{Network, index};

/// Per junction, whether it lies in the component holding the most metres of required road:
/// a road counts there when both its ends do.
pub(crate) fn largest(network: &Network<'_>) -> Vec<bool> {
    let component = components(network);
    let count = component.iter().map(|&c| c as usize + 1).max().unwrap_or(0);
    let mut required = vec![0.0f64; count];
    for (road, &[tail, head]) in network.roads.iter().zip(&network.ends) {
        let (tail, head) = (component[tail as usize], component[head as usize]);
        if road.required && tail == head {
            required[tail as usize] += road.length;
        }
    }
    let Some(best) = (0..count).max_by(|&a, &b| required[a].total_cmp(&required[b])) else {
        return Vec::new();
    };
    component.into_iter().map(|c| c as usize == best).collect()
}

/// The strongly connected component of each junction, by Tarjan's algorithm on an explicit
/// stack.
fn components(network: &Network<'_>) -> Vec<u32> {
    const UNSEEN: u32 = u32::MAX;
    let n = network.junctions();
    let mut order = vec![UNSEEN; n];
    let mut low = vec![0u32; n];
    let mut component = vec![UNSEEN; n];
    let mut stack: Vec<u32> = Vec::new();
    let mut calls: Vec<(u32, usize)> = Vec::new();
    let (mut seen, mut found) = (0u32, 0u32);
    for root in 0..n {
        if order[root] != UNSEEN {
            continue;
        }
        let root = index(root);
        order[root as usize] = seen;
        low[root as usize] = seen;
        seen += 1;
        stack.push(root);
        calls.push((root, 0));
        while let Some(&mut (junction, ref mut next)) = calls.last_mut() {
            let out = network.out(junction);
            if let Some(&arc) = out.get(*next) {
                *next += 1;
                let to = network.arcs[arc as usize].to;
                if order[to as usize] == UNSEEN {
                    order[to as usize] = seen;
                    low[to as usize] = seen;
                    seen += 1;
                    stack.push(to);
                    calls.push((to, 0));
                } else if component[to as usize] == UNSEEN {
                    low[junction as usize] = low[junction as usize].min(order[to as usize]);
                }
                continue;
            }
            calls.pop();
            if let Some(&(parent, _)) = calls.last() {
                low[parent as usize] = low[parent as usize].min(low[junction as usize]);
            }
            if low[junction as usize] == order[junction as usize] {
                while let Some(member) = stack.pop() {
                    component[member as usize] = found;
                    if member == junction {
                        break;
                    }
                }
                found += 1;
            }
        }
    }
    component
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Variant;
    use crate::tests::road;

    #[test]
    fn a_one_way_street_out_of_the_network_is_cut_off() {
        // A two-way triangle 0-1-2, and a one-way street from 2 out to 3, with no way back.
        let roads = [
            road(0, 1, Some(10), Some(10), true),
            road(1, 2, Some(10), Some(10), true),
            road(2, 0, Some(10), Some(10), true),
            road(2, 3, Some(10), None, true),
        ];
        let directed = Network::new(&roads, Variant::Directed);
        assert_eq!(largest(&directed), [true, true, true, false]);
        // Undirected, the one-way street is a road like any other.
        let undirected = Network::new(&roads, Variant::Undirected);
        assert_eq!(largest(&undirected), [true; 4]);
    }

    #[test]
    fn the_component_with_the_most_required_road_is_kept() {
        // Two separate pairs: 0-1 with a long required road, 2-3 with a short one.
        let mut long = road(0, 1, Some(10), Some(10), true);
        long.length = 500.0;
        let roads = [long, road(2, 3, Some(10), Some(10), true)];
        let network = Network::new(&roads, Variant::Directed);
        assert_eq!(largest(&network), [true, true, false, false]);
    }
}
