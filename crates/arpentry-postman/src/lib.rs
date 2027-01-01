//! Circuits: a closed walk that covers every road of a region and comes back, as the Chinese
//! postman problem asks.
//!
//! `docs/circuits.md` is the investigation behind this crate. A [`Request`] names a region,
//! a [`Variant`] and the classes of road to cover; the roads come from a routing archive
//! ([`circuit`]), or are given ([`solve()`]). The variants:
//!
//! - **directed**: every way a road may be travelled is covered, so a two-way road twice and
//!   a one-way road once. Two-way roads enter and leave each junction as often, so only
//!   one-way roads unbalance it, and the least time that balances them is a minimum-cost
//!   flow (`flow`). Exact.
//! - **undirected**: every road once, in either direction, one-way or not. Junctions with an
//!   odd number of road ends are matched in pairs walked between (`matching`), by a
//!   heuristic whose distance from the best is bounded in the answer.
//!
//! The mixed problem -- one-way roads one way, two-way roads once either way -- is NP-hard,
//! and neither variant pretends to solve it.
//!
//! The modules, from the roads in to the circuit out:
//!
//! - [`region`], the polygons a circuit covers;
//! - [`request`], a circuit as asked in a query string;
//! - `network`, the roads with their junctions numbered, and a reusable Dijkstra;
//! - `reach`, the component a closed walk can cover;
//! - `flow` and `matching`, the extra walking of each variant;
//! - `euler`, the order of the walk, turning as little as it can;
//! - [`solve`](mod@solve), all of them in turn;
//! - [`answer`], the circuit as `GeoJSON`;
//! - [`roads`], the same over a routing archive.
//!
//! It is single-threaded and reads no clock, so it builds for `wasm32-unknown-unknown` and
//! gives the same answer anywhere.

pub mod answer;
mod euler;
mod flow;
mod matching;
mod network;
mod reach;
pub mod region;
pub mod request;
pub mod roads;
pub mod solve;

pub use answer::feature;
pub use network::{Road, Variant};
pub use region::{Position, Region, RegionError};
pub use request::{Request, RequestError};
pub use roads::{Answered, CircuitError, Limits, MARGIN, circuit};
pub use solve::{Circuit, Step, solve};

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Where a test's junction lies: on a grid of ten columns, a hundred metres or so apart.
    fn position(junction: u32) -> Position {
        [
            7.0 + f64::from(junction % 10) * 0.0013,
            46.0 + f64::from(junction / 10) * 0.0009,
        ]
    }

    /// A straight road between two junctions, a hundred metres long.
    pub(crate) fn road(
        tail: u32,
        head: u32,
        forward: Option<u32>,
        backward: Option<u32>,
        required: bool,
    ) -> Road {
        Road {
            tail,
            head,
            forward,
            backward,
            length: 100.0,
            required,
            shape: vec![position(tail), position(head)],
            heights: vec![f32::NAN; 2],
        }
    }

    /// Roads between random junctions: some one-way, most required, at random times.
    pub(crate) fn random(seed: u64, junctions: u32, roads: usize) -> Vec<Road> {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = |below: u32| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            u32::try_from(state >> 33).expect("31 bits") % below
        };
        let mut made = Vec::with_capacity(roads);
        while made.len() < roads {
            let (tail, head) = (next(junctions), next(junctions));
            if tail == head {
                continue;
            }
            let time = 1 + next(100);
            let (forward, backward) = match next(4) {
                0 => (Some(time), None),
                1 => (None, Some(time)),
                _ => (Some(time), Some(time + next(20))),
            };
            made.push(road(tail, head, forward, backward, next(10) < 7));
        }
        made
    }

    /// Checks a circuit from scratch: it is a closed walk, it walks every road the way the
    /// variant allows, and it covers every required road it does not leave out exactly once
    /// the variant's way.
    pub(crate) fn check(roads: &[Road], circuit: &Circuit) {
        let ends = |step: &Step| {
            let road = &roads[step.road as usize];
            if step.forward {
                (road.tail, road.head)
            } else {
                (road.head, road.tail)
            }
        };
        for pair in circuit.steps.windows(2) {
            assert_eq!(ends(&pair[0]).1, ends(&pair[1]).0, "the walk is contiguous");
        }
        if let (Some(first), Some(last)) = (circuit.steps.first(), circuit.steps.last()) {
            assert_eq!(ends(last).1, ends(first).0, "the walk comes back");
        }
        let mut covered = vec![[0u32; 2]; roads.len()];
        for step in &circuit.steps {
            let road = &roads[step.road as usize];
            if circuit.variant == Variant::Directed {
                assert!(
                    road.allows(step.forward),
                    "directed, a road is walked its way"
                );
            }
            if step.service {
                assert!(road.required, "only a required road is covered");
                covered[step.road as usize][usize::from(step.forward)] += 1;
            }
        }
        for (at, road) in roads.iter().enumerate() {
            let at_ = u32::try_from(at).unwrap();
            let [backward, forward] = covered[at];
            if !road.required || circuit.left_out.contains(&at_) {
                assert_eq!(forward + backward, 0, "road {at} is not covered");
                continue;
            }
            match circuit.variant {
                Variant::Directed => {
                    assert_eq!(forward, u32::from(road.forward.is_some()), "road {at}");
                    assert_eq!(backward, u32::from(road.backward.is_some()), "road {at}");
                }
                Variant::Undirected => assert_eq!(forward + backward, 1, "road {at}"),
            }
        }
    }

    /// The milliseconds a circuit walks between required roads.
    fn deadhead(roads: &[Road], circuit: &Circuit) -> u64 {
        circuit
            .steps
            .iter()
            .filter(|step| !step.service)
            .map(|step| u64::from(roads[step.road as usize].time(step.forward)))
            .sum()
    }

    #[test]
    fn a_region_with_no_road_to_cover_is_a_circuit_of_no_steps() {
        let passed = road(0, 1, Some(10), Some(10), false);
        for variant in [Variant::Directed, Variant::Undirected] {
            for roads in [&[][..], std::slice::from_ref(&passed)] {
                let circuit = solve(roads, variant, Some(position(0)));
                check(roads, &circuit);
                assert!(circuit.steps.is_empty());
                assert_eq!(circuit.bound, 0);
            }
        }
    }

    #[test]
    fn two_way_streets_need_no_way_back() {
        // A square of two-way streets, every one required: each is walked once each way.
        let roads = [
            road(0, 1, Some(10), Some(10), true),
            road(1, 11, Some(10), Some(10), true),
            road(11, 10, Some(10), Some(10), true),
            road(10, 0, Some(10), Some(10), true),
        ];
        let circuit = solve(&roads, Variant::Directed, None);
        check(&roads, &circuit);
        assert_eq!(circuit.steps.len(), 8);
        assert_eq!(deadhead(&roads, &circuit), 0);
        // Round the block one way, then the other: no U-turn but where it changes direction.
        let u_turns = circuit
            .steps
            .windows(2)
            .filter(|pair| pair[0].road == pair[1].road)
            .count();
        assert!(u_turns <= 2, "{:?}", circuit.steps);
    }

    #[test]
    fn a_one_way_diagonal_is_walked_back_round_the_block() {
        // One-way streets round a square, 0 → 1 → 11 → 10 → 0, and a one-way diagonal from 0
        // to 11. The diagonal leaves 0 once more than it is entered, and enters 11 once more:
        // the way back from 11 to 0 is round the block, 11 → 10 → 0, at 10 + 10.
        let roads = [
            road(0, 1, Some(10), None, true),
            road(1, 11, Some(10), None, true),
            road(11, 10, Some(10), None, true),
            road(10, 0, Some(10), None, true),
            road(0, 11, Some(14), None, true),
        ];
        let circuit = solve(&roads, Variant::Directed, Some([7.0, 46.0]));
        check(&roads, &circuit);
        assert_eq!(deadhead(&roads, &circuit), 20);
        assert_eq!(circuit.bound, 20, "exact, as the required roads all meet");
        assert_eq!(
            roads[circuit.steps[0].road as usize].tail, 0,
            "it starts at 0"
        );
    }

    #[test]
    fn a_dead_end_is_walked_back_undirected() {
        // A street of two roads, 0 - 1 - 2: its ends are odd, and the way back is the street.
        let roads = [
            road(0, 1, Some(10), Some(10), true),
            road(1, 2, Some(10), Some(10), true),
        ];
        let circuit = solve(&roads, Variant::Undirected, None);
        check(&roads, &circuit);
        assert_eq!(circuit.steps.len(), 4);
        assert_eq!(deadhead(&roads, &circuit), 20);
        assert_eq!(circuit.bound, 20);
    }

    #[test]
    fn undirected_a_one_way_street_is_walked_either_way() {
        // A triangle of one-way streets the same way round, and a one-way street that leaves
        // it: undirected, it is a triangle and a dead end.
        let roads = [
            road(0, 1, Some(10), None, true),
            road(1, 2, Some(10), None, true),
            road(2, 0, Some(10), None, true),
            road(3, 2, Some(10), None, true),
        ];
        let circuit = solve(&roads, Variant::Undirected, None);
        check(&roads, &circuit);
        assert!(circuit.left_out.is_empty());
        assert_eq!(deadhead(&roads, &circuit), 10);
        // Directed, the street that leaves cannot be come back to.
        let directed = solve(&roads, Variant::Directed, None);
        check(&roads, &directed);
        assert_eq!(directed.left_out, [3]);
    }

    #[test]
    fn required_roads_apart_are_joined() {
        // Two required squares joined only by a road that is not required.
        let square = |a: u32, b: u32, c: u32, d: u32| {
            [
                road(a, b, Some(10), Some(10), true),
                road(b, c, Some(10), Some(10), true),
                road(c, d, Some(10), Some(10), true),
                road(d, a, Some(10), Some(10), true),
            ]
        };
        let mut roads: Vec<Road> = square(0, 1, 11, 10).into();
        roads.extend(square(3, 4, 14, 13));
        roads.push(road(1, 2, Some(10), Some(10), false));
        roads.push(road(2, 3, Some(10), Some(10), false));
        for variant in [Variant::Directed, Variant::Undirected] {
            let circuit = solve(&roads, variant, None);
            check(&roads, &circuit);
            assert_eq!(deadhead(&roads, &circuit), 40, "{variant}");
            // Each square alone is balanced: only joining them costs anything.
            assert_eq!(circuit.bound, 0, "{variant}");
        }
    }

    #[test]
    fn every_random_circuit_holds() {
        for seed in 0..100 {
            let roads = random(seed, 30, 60);
            for variant in [Variant::Directed, Variant::Undirected] {
                let circuit = solve(&roads, variant, None);
                check(&roads, &circuit);
                // Timed as the bound is: as walked directed, at the mean of both ways
                // undirected.
                let walked: u64 = circuit
                    .steps
                    .iter()
                    .filter(|step| !step.service)
                    .map(|step| {
                        let road = &roads[step.road as usize];
                        u64::from(match variant {
                            Variant::Directed => road.time(step.forward),
                            Variant::Undirected => u32::midpoint(road.time(true), road.time(false)),
                        })
                    })
                    .sum();
                assert!(circuit.bound <= walked, "seed {seed} {variant}");
            }
        }
    }
}
