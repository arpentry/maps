//! The order a circuit walks its traversals in: an Euler circuit that turns as little as it
//! can.
//!
//! Any Euler circuit covers the same traversals at the same cost, but Hierholzer's
//! algorithm picks each next road at random, and a circuit that U-turns at every junction
//! is one no one can follow. So a junction's arrivals are first paired with its departures
//! by the smallest turn, which splits the traversals into cycles; then cycles meeting at a
//! junction are joined by exchanging two of its pairs, the exchange that costs the least
//! turning first, until one cycle is left. A U-turn remains where a road ends, and where an
//! exchange needs it.
//!
//! Undirected, a traversal has no direction until it is walked, and any two road ends at a
//! junction may be paired: the walk gives each its direction.

use std::f64::consts::PI;

use crate::network::{Network, index};

/// A traversal to walk: a road, the way it goes if the circuit is directed, and whether it
/// is a required road's coverage or a way between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Use {
    pub road: u32,
    /// From the road's tail to its head. Undirected, the walk decides, and this is taken to
    /// be `true` until it does.
    pub forward: bool,
    pub service: bool,
}

/// A traversal as walked: which use, and whether from the road's tail to its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Walked {
    pub using: u32,
    pub forward: bool,
}

/// The uses in an order that walks each once, a closed walk starting at `start` when it is
/// one of their junctions.
///
/// # Panics
///
/// Directed, if a junction is not left as often as it is entered; undirected, if a junction
/// has an odd number of road ends; either way, if the uses do not all meet.
pub(crate) fn circuit(network: &Network<'_>, uses: &[Use], start: Option<u32>) -> Vec<Walked> {
    if uses.is_empty() {
        return Vec::new();
    }
    let ends = Ends {
        network,
        uses,
        directed: network.variant == crate::Variant::Directed,
    };
    let mut at: Vec<Vec<u32>> = vec![Vec::new(); network.junctions()];
    for end in 0..index(uses.len() * 2) {
        at[ends.junction(end) as usize].push(end);
    }
    let mut transitions = Transitions::new(&ends, &at);
    let cycle = transitions.cycles();
    transitions.join(&ends, &cycle);

    let first = start
        .and_then(|start| {
            at[start as usize]
                .iter()
                .copied()
                .find(|&end| ends.departs(end))
        })
        .unwrap_or(0);
    let mut walked = Vec::with_capacity(uses.len());
    let mut end = first;
    loop {
        let using = end / 2;
        walked.push(Walked {
            using,
            forward: end.is_multiple_of(2) == uses[using as usize].forward,
        });
        end = transitions.partner[(end ^ 1) as usize];
        if end == first {
            break;
        }
    }
    assert_eq!(walked.len(), uses.len(), "the uses all meet");
    walked
}

/// The two ends of every use: end `2u` is where use `u` starts, by its own direction, and
/// `2u + 1` where it ends.
struct Ends<'a> {
    network: &'a Network<'a>,
    uses: &'a [Use],
    directed: bool,
}

impl Ends<'_> {
    /// Whether an end lies at its road's tail.
    fn at_tail(&self, end: u32) -> bool {
        end.is_multiple_of(2) == self.uses[(end / 2) as usize].forward
    }

    fn junction(&self, end: u32) -> u32 {
        let [tail, head] = self.network.ends[self.uses[(end / 2) as usize].road as usize];
        if self.at_tail(end) { tail } else { head }
    }

    /// Whether a walk may leave by an end: directed, only where its use starts.
    fn departs(&self, end: u32) -> bool {
        !self.directed || end.is_multiple_of(2)
    }

    /// How far, in radians, a walk turns arriving by one end and leaving by another: none
    /// straight on, π for a U-turn.
    fn turn(&self, arriving: u32, leaving: u32) -> f64 {
        let bearing = |end: u32| {
            self.network
                .bearing(self.uses[(end / 2) as usize].road, self.at_tail(end))
        };
        // Both bearings point away from the junction: straight on, they are opposite.
        let between = (bearing(arriving) - bearing(leaving)).rem_euclid(2.0 * PI);
        let turn = PI - between.min(2.0 * PI - between);
        // To a microradian: the last bit of an arctangent differs between a laptop's library
        // and wasm's, and would order two turns as good as each other differently, and with
        // them the whole circuit.
        (turn * 1e6).round() / 1e6
    }
}

/// The pairs of ends a walk arrives by and leaves by, at every junction.
struct Transitions {
    /// Each pair, the end arrived by first.
    pairs: Vec<[u32; 2]>,
    /// Each end's partner: the end walked out of after arriving by it, and the other way.
    partner: Vec<u32>,
    /// The pairs at each junction.
    at: Vec<Vec<u32>>,
}

impl Transitions {
    /// The ends at each junction paired by the smallest turn, the smallest first.
    fn new(ends: &Ends<'_>, at: &[Vec<u32>]) -> Self {
        let mut made = Transitions {
            pairs: Vec::new(),
            partner: vec![u32::MAX; ends.uses.len() * 2],
            at: vec![Vec::new(); at.len()],
        };
        for (junction, here) in at.iter().enumerate() {
            let mut options: Vec<(f64, u32, u32)> = Vec::new();
            for (i, &a) in here.iter().enumerate() {
                for &b in &here[i + 1..] {
                    // Directed, an arrival is an odd end and a departure an even one.
                    match (ends.directed, a % 2, b % 2) {
                        (false, _, _) | (true, 1, 0) => options.push((ends.turn(a, b), a, b)),
                        (true, 0, 1) => options.push((ends.turn(b, a), b, a)),
                        _ => {}
                    }
                }
            }
            options.sort_by(|x, y| x.0.total_cmp(&y.0));
            for (_, a, b) in options {
                if made.partner[a as usize] == u32::MAX && made.partner[b as usize] == u32::MAX {
                    made.partner[a as usize] = b;
                    made.partner[b as usize] = a;
                    made.at[junction].push(index(made.pairs.len()));
                    made.pairs.push([a, b]);
                }
            }
            assert!(
                here.iter()
                    .all(|&end| made.partner[end as usize] != u32::MAX),
                "every junction is left as often as it is entered"
            );
        }
        made
    }

    /// The cycle each use lies on, following the pairs.
    fn cycles(&self) -> Vec<u32> {
        let uses = self.partner.len() / 2;
        let mut cycle = vec![u32::MAX; uses];
        let mut cycles = 0;
        for first in 0..index(uses) {
            if cycle[first as usize] != u32::MAX {
                continue;
            }
            let mut end = first * 2;
            while cycle[(end / 2) as usize] == u32::MAX {
                cycle[(end / 2) as usize] = cycles;
                end = self.partner[(end ^ 1) as usize];
            }
            cycles += 1;
        }
        cycle
    }

    /// Joins the cycles into one. Two pairs at a junction, `(a, b)` and `(c, d)`, on two
    /// cycles, become `(a, d)` and `(c, b)`: one cycle. The exchanges that add the least
    /// turning go first, each pair exchanged once; whatever cycles are still apart then meet
    /// at some junction, and are joined there whatever it costs.
    fn join(&mut self, ends: &Ends<'_>, cycle: &[u32]) {
        let count = cycle.iter().map(|&c| c as usize + 1).max().unwrap_or(0);
        let mut joined = Joined::new(count);
        let cost = |[a, b]: [u32; 2]| ends.turn(a, b);
        let mut options: Vec<(f64, u32, u32)> = Vec::new();
        for here in &self.at {
            for (i, &one) in here.iter().enumerate() {
                for &other in &here[i + 1..] {
                    let ([a, b], [c, d]) = (self.pairs[one as usize], self.pairs[other as usize]);
                    if cycle[(a / 2) as usize] != cycle[(c / 2) as usize] {
                        let extra = cost([a, d]) + cost([c, b]) - cost([a, b]) - cost([c, d]);
                        options.push((extra, one, other));
                    }
                }
            }
        }
        options.sort_by(|x, y| x.0.total_cmp(&y.0));
        let on = |made: &Transitions, pair: u32| cycle[(made.pairs[pair as usize][0] / 2) as usize];
        let mut spent = vec![false; self.pairs.len()];
        for (_, one, other) in options {
            if spent[one as usize] || spent[other as usize] {
                continue;
            }
            if joined.join(on(self, one), on(self, other)) {
                self.exchange(one, other);
                spent[one as usize] = true;
                spent[other as usize] = true;
            }
        }
        for at in 0..self.at.len() {
            let Some(&one) = self.at[at].first() else {
                continue;
            };
            for next in 1..self.at[at].len() {
                let other = self.at[at][next];
                if joined.join(on(self, one), on(self, other)) {
                    self.exchange(one, other);
                }
            }
        }
    }

    /// Makes two pairs at a junction, `(a, b)` and `(c, d)`, the pairs `(a, d)` and `(c, b)`.
    fn exchange(&mut self, one: u32, other: u32) {
        let ([a, b], [c, d]) = (self.pairs[one as usize], self.pairs[other as usize]);
        self.pairs[one as usize] = [a, d];
        self.pairs[other as usize] = [c, b];
        for (x, y) in [(a, d), (c, b)] {
            self.partner[x as usize] = y;
            self.partner[y as usize] = x;
        }
    }
}

/// Which cycles have been joined into one: a union-find.
struct Joined {
    parent: Vec<u32>,
}

impl Joined {
    fn new(cycles: usize) -> Self {
        Joined {
            parent: (0..cycles).map(index).collect(),
        }
    }

    fn root(&mut self, mut cycle: u32) -> u32 {
        while self.parent[cycle as usize] != cycle {
            let grand = self.parent[self.parent[cycle as usize] as usize];
            self.parent[cycle as usize] = grand;
            cycle = grand;
        }
        cycle
    }

    /// Joins two cycles, or says they were one already.
    fn join(&mut self, one: u32, other: u32) -> bool {
        let (one, other) = (self.root(one), self.root(other));
        if one == other {
            return false;
        }
        self.parent[other as usize] = one;
        true
    }
}
