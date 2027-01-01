//! The undirected parity: which junctions an undirected circuit walks between again, and the
//! bound no circuit can beat.
//!
//! A closed walk passes through a junction as often as it leaves it, so every junction it
//! meets has an even number of road ends walked. Where the required roads leave an odd
//! number, the circuit walks some path to another such junction once more. The cheapest
//! choice is a minimum-weight perfect matching of the odd junctions by the times between
//! them. A town has thousands of odd junctions -- every T-junction is one -- which an exact
//! matching (Edmonds' blossoms over every pair) would take too long for, so it is a
//! heuristic: each junction is offered its nearest few, matched cheapest first, and the
//! pairs improved two by two while that saves anything.
//!
//! Measured on Lausanne by car against an exact matching: 2.4% above the best over 302 odd
//! junctions (a square kilometre), and 5.2% above the best over 3,128 (nine), each junction
//! there offered its 48 nearest. Offered 8 rather than 16, the first was 9.5% above.
//!
//! Every odd junction is matched to some other at least as far as its nearest, so half the
//! sum of the nearest distances is a lower bound on the best matching ([`bound`]): the answer
//! carries it, and with it how far from the best it could be.

use std::collections::HashMap;

use crate::network::{Arc, Network, Search, index};

/// How many of its nearest odd junctions each one is offered.
const NEAREST: usize = 16;
/// The most passes over the pairs improving them two by two.
const PASSES: usize = 16;

/// The pairs the odd junctions are matched in, and what walking between them costs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pairing {
    pub pairs: Vec<[u32; 2]>,
    pub cost: u64,
}

/// A lower bound on what the best matching of `odd` costs: half the sum of the distances
/// from each to the nearest other.
pub(crate) fn bound(
    network: &Network<'_>,
    usable: impl Fn(&Arc) -> bool,
    odd: &[u32],
    search: &mut Search,
) -> u64 {
    let mut is_odd = vec![false; network.junctions()];
    for &junction in odd {
        is_odd[junction as usize] = true;
    }
    let mut nearest = 0;
    for &junction in odd {
        search.run(network, &[junction], &usable, |settled, distance| {
            let found = settled != junction && is_odd[settled as usize];
            if found {
                nearest += distance;
            }
            found
        });
    }
    nearest / 2
}

/// Matches `odd`, an even number of junctions any of which reaches any other over the arcs
/// `usable` allows.
pub(crate) fn pair(
    network: &Network<'_>,
    usable: impl Fn(&Arc) -> bool + Copy,
    odd: &[u32],
    search: &mut Search,
) -> Pairing {
    let mut matching = Matching::offer(network, usable, odd, search);
    matching.greedily();
    matching.leftovers(network, usable, odd, search);
    matching.improve(network, usable, odd, search);
    let mut pairs = Vec::with_capacity(odd.len() / 2);
    let mut cost = 0;
    for (at, &other) in matching.mate.iter().enumerate() {
        let at = index(at);
        if other != NOT && at < other {
            pairs.push([odd[at as usize], odd[other as usize]]);
            cost += matching.known[&key(at, other)];
        }
    }
    Pairing { pairs, cost }
}

/// Not a junction, or none yet.
const NOT: u32 = u32::MAX;

/// The key of a pair of odd junctions, by their places among them, whichever comes first.
fn key(a: u32, b: u32) -> (u32, u32) {
    (a.min(b), a.max(b))
}

/// A matching under way: odd junctions by their places among them.
struct Matching {
    /// Each junction's place among the odd ones, or [`NOT`].
    which: Vec<u32>,
    /// The pairs each junction is offered, cheapest first: the time, and the two.
    candidates: Vec<(u64, u32, u32)>,
    /// The times found between pairs.
    known: HashMap<(u32, u32), u64>,
    /// How far apart pairs are at least, where a search gave up before it found out.
    beyond: HashMap<(u32, u32), u64>,
    mate: Vec<u32>,
}

impl Matching {
    /// Offers each odd junction its [`NEAREST`] odd junctions.
    fn offer(
        network: &Network<'_>,
        usable: impl Fn(&Arc) -> bool + Copy,
        odd: &[u32],
        search: &mut Search,
    ) -> Self {
        let mut which = vec![NOT; network.junctions()];
        for (at, &junction) in odd.iter().enumerate() {
            which[junction as usize] = index(at);
        }
        let mut known = HashMap::new();
        let mut candidates = Vec::new();
        for (at, &junction) in odd.iter().enumerate() {
            let at = index(at);
            let mut found = 0;
            search.run(network, &[junction], usable, |settled, distance| {
                let other = which[settled as usize];
                if other == NOT || other == at {
                    return false;
                }
                found += 1;
                known.insert(key(at, other), distance);
                candidates.push((distance, at, other));
                found == NEAREST
            });
        }
        candidates.sort_unstable();
        Matching {
            which,
            candidates,
            known,
            beyond: HashMap::new(),
            mate: vec![NOT; odd.len()],
        }
    }

    fn join(&mut self, a: u32, b: u32) {
        self.mate[a as usize] = b;
        self.mate[b as usize] = a;
    }

    /// Matches the pairs offered, cheapest first, while both are free.
    fn greedily(&mut self) {
        for at in 0..self.candidates.len() {
            let (_, a, b) = self.candidates[at];
            if self.mate[a as usize] == NOT && self.mate[b as usize] == NOT {
                self.join(a, b);
            }
        }
    }

    /// Matches what the nearest few left unmatched, each to the nearest one still unmatched.
    fn leftovers(
        &mut self,
        network: &Network<'_>,
        usable: impl Fn(&Arc) -> bool,
        odd: &[u32],
        search: &mut Search,
    ) {
        for at in 0..index(odd.len()) {
            if self.mate[at as usize] != NOT {
                continue;
            }
            let mut matched = None;
            search.run(
                network,
                &[odd[at as usize]],
                &usable,
                |settled, distance| {
                    let other = self.which[settled as usize];
                    let free = other != NOT && other != at && self.mate[other as usize] == NOT;
                    if free {
                        matched = Some((other, distance));
                    }
                    free
                },
            );
            if let Some((other, distance)) = matched {
                self.join(at, other);
                self.known.insert(key(at, other), distance);
            }
        }
    }

    /// Two pairs (a, b) and (c, d) become (a, c) and (b, d) where that costs less, `a` and
    /// `c` near each other. How far `b` is from `d` is searched for only as far as would make
    /// the exchange worth it, and a search that gave up says how far it is at least. After
    /// the first pass, only the junctions whose mates changed in the last are looked at
    /// again: nothing else about the others has.
    fn improve(
        &mut self,
        network: &Network<'_>,
        usable: impl Fn(&Arc) -> bool + Copy,
        odd: &[u32],
        search: &mut Search,
    ) {
        let mut changed = vec![true; odd.len()];
        for _ in 0..PASSES {
            let mut changing = vec![false; odd.len()];
            for at in 0..self.candidates.len() {
                let (ac, a, c) = self.candidates[at];
                if !changed[a as usize] && !changed[c as usize] {
                    continue;
                }
                let (b, d) = (self.mate[a as usize], self.mate[c as usize]);
                if b == c || b == NOT || d == NOT {
                    continue;
                }
                let (ab, cd) = (self.known[&key(a, b)], self.known[&key(c, d)]);
                let Some(worth) = (ab + cd).checked_sub(ac).filter(|&worth| worth > 0) else {
                    continue;
                };
                if self
                    .beyond
                    .get(&key(b, d))
                    .is_some_and(|&least| least >= worth)
                {
                    continue;
                }
                let ends = [odd[b as usize], odd[d as usize]];
                let bd = self.known.get(&key(b, d)).copied().or_else(|| {
                    let found = within(network, usable, search, ends, worth);
                    match found {
                        Some(bd) => _ = self.known.insert(key(b, d), bd),
                        None => _ = self.beyond.insert(key(b, d), worth),
                    }
                    found
                });
                if bd.is_some_and(|bd| bd < worth) {
                    self.join(a, c);
                    self.join(b, d);
                    for junction in [a, b, c, d] {
                        changing[junction as usize] = true;
                    }
                }
            }
            if !changing.contains(&true) {
                break;
            }
            changed = changing;
        }
    }
}

/// How far one junction is from another, where that is less than `limit`.
fn within(
    network: &Network<'_>,
    usable: impl Fn(&Arc) -> bool,
    search: &mut Search,
    [from, to]: [u32; 2],
    limit: u64,
) -> Option<u64> {
    let mut found = None;
    search.run(network, &[from], usable, |settled, distance| {
        if settled == to && distance < limit {
            found = Some(distance);
        }
        found.is_some() || distance >= limit
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Variant;
    use crate::tests::random;

    /// The best matching, by trying every one: for a handful of junctions.
    fn exact(distances: &[Vec<u64>]) -> u64 {
        let n = distances.len();
        let mut best = vec![u64::MAX; 1 << n];
        best[0] = 0;
        for set in 0..1usize << n {
            if best[set] == u64::MAX {
                continue;
            }
            let Some(first) = (0..n).find(|&i| set & (1 << i) == 0) else {
                continue;
            };
            for (other, &distance) in distances[first].iter().enumerate().skip(first + 1) {
                if set & (1 << other) == 0 && distance != u64::MAX {
                    let next = set | (1 << first) | (1 << other);
                    best[next] = best[next].min(best[set] + distance);
                }
            }
        }
        best[(1 << n) - 1]
    }

    #[test]
    fn a_matching_is_near_the_best_and_above_its_bound() {
        let (mut found, mut optimum) = (0u64, 0u64);
        let mut instances = 0;
        for seed in 0..200 {
            let roads = random(seed, 14, 22);
            let network = Network::new(&roads, Variant::Undirected);
            let kept = crate::reach::largest(&network);
            let usable = |arc: &Arc| kept[arc.from as usize] && kept[arc.to as usize];
            let mut degree = vec![0u32; network.junctions()];
            for (road, &[tail, head]) in roads.iter().zip(&network.ends) {
                if road.required && kept[tail as usize] && kept[head as usize] {
                    degree[tail as usize] += 1;
                    degree[head as usize] += 1;
                }
            }
            let odd: Vec<u32> = (0..network.junctions())
                .filter(|&j| degree[j] % 2 == 1)
                .map(index)
                .collect();
            if odd.is_empty() || odd.len() > 16 {
                continue;
            }
            let mut search = Search::new(network.junctions());
            let pairing = pair(&network, usable, &odd, &mut search);
            let bound = bound(&network, usable, &odd, &mut search);
            let mut distances = vec![vec![u64::MAX; odd.len()]; odd.len()];
            for (i, &junction) in odd.iter().enumerate() {
                search.run(&network, &[junction], usable, |settled, distance| {
                    if let Some(j) = odd.iter().position(|&o| o == settled) {
                        distances[i][j] = distance;
                    }
                    false
                });
            }
            let best = exact(&distances);
            assert_eq!(pairing.pairs.len() * 2, odd.len(), "seed {seed}");
            assert!(bound <= best, "seed {seed}");
            assert!(pairing.cost >= best, "seed {seed}");
            found += pairing.cost;
            optimum += best;
            instances += 1;
        }
        assert!(instances > 50);
        // Measured: 0.6% over the best, all 200 graphs together.
        assert!(found * 100 <= optimum * 102, "{found} against {optimum}");
    }
}
