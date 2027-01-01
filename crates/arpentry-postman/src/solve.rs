//! A circuit over roads, from the roads to the order they are walked in.

use crate::euler::{self, Use};
use crate::flow::Flow;
use crate::matching;
use crate::network::{Arc, Network, Road, Search, Variant, index};
use crate::reach;
use crate::region::Position;

/// A closed walk that covers the required roads it can reach, in the order it walks them.
#[derive(Debug, Clone, PartialEq)]
pub struct Circuit {
    pub variant: Variant,
    pub steps: Vec<Step>,
    /// The required roads it does not cover, by their position among the roads: those it
    /// cannot reach and come back from without leaving the roads it was given.
    pub left_out: Vec<u32>,
    /// A lower bound on the milliseconds walked between required roads: no circuit over them
    /// walks less. Whatever else it walks, a circuit has to balance the required roads alone
    /// -- directed, enter each junction as often as it leaves it; undirected, meet each an
    /// even number of times -- and this is the least that costs. Directed, it is timed as
    /// walked, and where the required roads all meet it is what the circuit walks, for the
    /// circuit is then the best; undirected, each road is timed at the mean of its two
    /// directions. How far above it a circuit is says how far from the best it could be.
    pub bound: u64,
}

/// A road walked once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    /// The road, by its position among the roads.
    pub road: u32,
    /// From its tail to its head.
    pub forward: bool,
    /// Whether this walk covers a required road, or gets from one to the next.
    pub service: bool,
}

/// The circuit that covers every required road of `roads` the variant's way, walking the
/// least time between them -- exactly so directed, nearly so undirected -- starting from the
/// junction nearest `start`, if given.
///
/// Required roads that fall apart are joined first by the shortest paths of a spanning tree
/// between their groups, which is the usual heuristic for the rural postman: a circuit then
/// is exact only where the required roads all meet.
#[must_use]
pub fn solve(roads: &[Road], variant: Variant, start: Option<Position>) -> Circuit {
    let network = Network::new(roads, variant);
    let kept = reach::largest(&network);
    let usable = |arc: &Arc| kept[arc.from as usize] && kept[arc.to as usize];
    let inside = |road: usize| {
        let [tail, head] = network.ends[road];
        kept[tail as usize] && kept[head as usize]
    };

    let mut uses: Vec<Use> = Vec::new();
    let mut left_out = Vec::new();
    for (at, road) in roads.iter().enumerate() {
        if !road.required {
            continue;
        }
        if !inside(at) {
            left_out.push(index(at));
            continue;
        }
        let number = index(at);
        match variant {
            Variant::Directed => {
                for forward in [true, false] {
                    if road.allows(forward) {
                        uses.push(Use {
                            road: number,
                            forward,
                            service: true,
                        });
                    }
                }
            }
            Variant::Undirected => uses.push(Use {
                road: number,
                forward: true,
                service: true,
            }),
        }
    }

    let required = uses.clone();
    let mut search = Search::new(network.junctions());
    let joined = connect(&network, usable, &mut uses, &mut search);
    let bound = match variant {
        Variant::Directed => {
            let walked = balance(&network, usable, &mut uses);
            if joined {
                walked
            } else {
                balance(&network, usable, &mut required.clone())
            }
        }
        Variant::Undirected => {
            let bound = matching::bound(&network, usable, &odd(&network, &required), &mut search);
            parity(&network, usable, &mut uses, &mut search);
            bound
        }
    };

    let start = start.and_then(|start| nearest(&network, &uses, start));
    let mut walked = euler::circuit(&network, &uses, start);
    if variant == Variant::Undirected {
        // Timed at the mean of both ways, a circuit and the same circuit backwards cost the
        // same; timed as walked, uphill one way is downhill the other.
        let time = |forward: bool| -> u64 {
            walked
                .iter()
                .map(|walk| {
                    let road = &roads[uses[walk.using as usize].road as usize];
                    u64::from(road.time(walk.forward == forward))
                })
                .sum()
        };
        if time(false) < time(true) {
            walked.reverse();
            for walk in &mut walked {
                walk.forward = !walk.forward;
            }
        }
    }
    Circuit {
        variant,
        steps: walked
            .into_iter()
            .map(|walk| {
                let using = uses[walk.using as usize];
                Step {
                    road: using.road,
                    forward: walk.forward,
                    service: using.service,
                }
            })
            .collect(),
        left_out,
        bound,
    }
}

/// Adds the cheapest traversals that leave every junction as often as they enter it, and
/// answers what they cost.
fn balance(network: &Network<'_>, usable: impl Fn(&Arc) -> bool, uses: &mut Vec<Use>) -> u64 {
    let mut excess = vec![0i64; network.junctions()];
    for &using in uses.iter() {
        let [from, to] = ends(network, using);
        excess[to as usize] += 1;
        excess[from as usize] -= 1;
    }
    let flow = Flow::balance(network, |arc| usable(&network.arcs[arc as usize]), &excess);
    let mut cost = 0;
    for (arc, count) in flow.traversals() {
        let arc = network.arcs[arc as usize];
        for _ in 0..count {
            uses.push(deadhead(&arc));
            cost += u64::from(arc.cost);
        }
    }
    cost
}

/// Adds the paths that leave every junction with an even number of road ends.
fn parity(
    network: &Network<'_>,
    usable: impl Fn(&Arc) -> bool + Copy,
    uses: &mut Vec<Use>,
    search: &mut Search,
) {
    let odd = odd(network, uses);
    for [from, to] in matching::pair(network, usable, &odd, search).pairs {
        search.run(network, &[from], usable, |settled, _| settled == to);
        for arc in search.path(network, to) {
            uses.push(deadhead(&network.arcs[arc as usize]));
        }
    }
}

/// The junctions where the uses leave an odd number of road ends.
fn odd(network: &Network<'_>, uses: &[Use]) -> Vec<u32> {
    let mut degree = vec![0u32; network.junctions()];
    for using in uses {
        for junction in network.ends[using.road as usize] {
            degree[junction as usize] += 1;
        }
    }
    (0..network.junctions())
        .filter(|&junction| degree[junction] % 2 == 1)
        .map(index)
        .collect()
}

/// Where a use starts and ends.
fn ends(network: &Network<'_>, using: Use) -> [u32; 2] {
    let [tail, head] = network.ends[using.road as usize];
    if using.forward {
        [tail, head]
    } else {
        [head, tail]
    }
}

/// A use of an arc to get between required roads.
fn deadhead(arc: &Arc) -> Use {
    Use {
        road: arc.road,
        forward: arc.forward,
        service: false,
    }
}

/// Joins the groups of junctions the uses fall into, if more than one, by the shortest
/// paths of a spanning tree between them; whether they were one group already.
fn connect(
    network: &Network<'_>,
    usable: impl Fn(&Arc) -> bool + Copy,
    uses: &mut Vec<Use>,
    search: &mut Search,
) -> bool {
    // The groups, by a union-find over the junctions.
    let mut parent: Vec<u32> = (0..network.junctions()).map(index).collect();
    let mut touched = vec![false; network.junctions()];
    for using in uses.iter() {
        let [tail, head] = network.ends[using.road as usize];
        touched[tail as usize] = true;
        touched[head as usize] = true;
        let (a, b) = (root(&mut parent, tail), root(&mut parent, head));
        parent[b as usize] = a;
    }
    let mut group = vec![u32::MAX; network.junctions()];
    let mut members: Vec<Vec<u32>> = Vec::new();
    for junction in 0..network.junctions() {
        if !touched[junction] {
            continue;
        }
        let top = root(&mut parent, index(junction)) as usize;
        if group[top] == u32::MAX {
            group[top] = index(members.len());
            members.push(Vec::new());
        }
        group[junction] = group[top];
        members[group[top] as usize].push(index(junction));
    }
    let count = members.len();
    if count <= 1 {
        return true;
    }
    // From each group, the time to the nearest junction of every other, and which.
    let mut nearest = vec![vec![(u64::MAX, u32::MAX); count]; count];
    for (from, sources) in members.iter().enumerate() {
        let mut left = count - 1;
        search.run(network, sources, usable, |settled, distance| {
            let to = group[settled as usize];
            if to != u32::MAX && to as usize != from && nearest[from][to as usize].0 == u64::MAX {
                nearest[from][to as usize] = (distance, settled);
                left -= 1;
            }
            left == 0
        });
    }
    // Prim's spanning tree, each link the cheaper of its two directions.
    let link = |a: usize, b: usize| nearest[a][b].0.min(nearest[b][a].0);
    let mut joined = vec![false; count];
    let mut best: Vec<(u64, usize)> = (0..count).map(|other| (link(0, other), 0)).collect();
    joined[0] = true;
    for _ in 1..count {
        let Some(next) = (0..count)
            .filter(|&other| !joined[other] && best[other].0 != u64::MAX)
            .min_by_key(|&other| best[other].0)
        else {
            break;
        };
        joined[next] = true;
        let from = best[next].1;
        let (a, b) = if nearest[from][next].0 <= nearest[next][from].0 {
            (from, next)
        } else {
            (next, from)
        };
        let target = nearest[a][b].1;
        search.run(network, &members[a], usable, |settled, _| settled == target);
        for arc in search.path(network, target) {
            uses.push(deadhead(&network.arcs[arc as usize]));
        }
        for other in 0..count {
            if !joined[other] && link(next, other) < best[other].0 {
                best[other] = (link(next, other), next);
            }
        }
    }
    false
}

/// The representative of a junction's group in a union-find.
fn root(parent: &mut [u32], mut junction: u32) -> u32 {
    while parent[junction as usize] != junction {
        let grand = parent[parent[junction as usize] as usize];
        parent[junction as usize] = grand;
        junction = grand;
    }
    junction
}

/// The junction of a use nearest a position.
fn nearest(network: &Network<'_>, uses: &[Use], [lon, lat]: Position) -> Option<u32> {
    let scale = lat.to_radians().cos();
    let distance = |junction: u32| {
        let [x, y] = network.positions[junction as usize];
        ((x - lon) * scale).hypot(y - lat)
    };
    uses.iter()
        .flat_map(|using| network.ends[using.road as usize])
        .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
}
