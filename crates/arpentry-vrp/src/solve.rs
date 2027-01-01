//! The search: ruin and recreate.
//!
//! A first solution is built by regret insertion. Then, each iteration, a ruin takes some
//! jobs out of the current solution and a recreate puts them back, and the result becomes
//! the current solution if it costs no more than the best one seen and an allowance, which
//! shrinks to nothing over the run: the search wanders first and settles last, never far
//! from the best. That one is the answer.

use std::ops::ControlFlow;

use crate::plan::{Context, Plan};
use crate::problem::{Load, Problem};
use crate::random::Random;
use crate::recreate::{Noise, Recreate};
use crate::ruin::Ruin;
use crate::tour::Role;

/// How often the jobs taken out go back in the order of their urgency, and otherwise in a
/// random one.
const BY_REGRET: f64 = 0.75;

/// How much dearer than the best solution the current one may be as the search starts, as a
/// share of what the best one's tours cost. It shrinks to nothing in step with the
/// iterations left.
const ALLOWANCE: f64 = 0.08;

/// How much an iteration blurs what insertions cost, as a share of the dearest leg: an
/// amount drawn up to this, and small more often than large.
const BLUR: f64 = 0.1;

/// How long to search, and from which seed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// Iterations at most. By default 2,000, where a hundred jobs have usually settled.
    pub iterations: u32,
    /// Stop early after this many iterations without a better solution; `None` for never.
    pub idle: Option<u32>,
    /// The same problem, settings and seed give the same solution.
    pub seed: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            iterations: 2000,
            idle: None,
            seed: 0,
        }
    }
}

/// Where a search is, as an observer is told after each iteration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub iteration: u32,
    /// The cost of the best solution so far, and of the current one.
    pub best: f64,
    pub current: f64,
}

/// A solution: the itinerary of every vehicle that leaves, and the jobs none does.
#[derive(Debug, Clone, PartialEq)]
pub struct Solution {
    pub itineraries: Vec<Itinerary>,
    /// Jobs no vehicle can do: out of reach, out of time, too heavy, or beyond the fleet.
    pub unassigned: Vec<usize>,
    /// What the itineraries cost, and the penalty of the jobs left undone.
    pub cost: f64,
    /// How many iterations the search ran.
    pub iterations: u32,
}

/// What a vehicle does: when it leaves, each visit, and when it is done.
#[derive(Debug, Clone, PartialEq)]
pub struct Itinerary {
    pub vehicle: usize,
    /// When it leaves its start: as late as it can without reaching its first stop later
    /// than it does.
    pub departure: u32,
    /// When it reaches its end, or leaves its last stop for a tour that ends there.
    pub arrival: u32,
    pub visits: Vec<Visit>,
    /// Seconds driven, and metres covered where the matrix knows them.
    pub travel: u32,
    pub distance: u64,
    pub cost: f64,
}

/// A stop of an itinerary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Visit {
    pub job: usize,
    pub role: Role,
    pub place: usize,
    /// When the vehicle arrives, starts the work, and leaves.
    pub arrival: u32,
    pub start: u32,
    pub departure: u32,
    /// What it carries as it leaves.
    pub load: Load,
}

/// A tour to start from: a vehicle, and the jobs it does in order, a shipment twice -- its
/// pickup, then its delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Given {
    pub vehicle: usize,
    pub jobs: Vec<usize>,
}

/// Solves a problem within `settings`.
#[must_use]
pub fn solve(problem: &Problem, settings: &Settings) -> Solution {
    solve_from(problem, settings, &[])
}

/// Solves a problem within `settings`, starting from the tours `given`.
///
/// The given tours are taken in their order as far as each keeps its windows, shift and
/// capacity, and every job they leave out is inserted where it costs least, as the first
/// solution's jobs are. With no iterations, that is the answer: tours someone edited, timed
/// and completed without being reordered. With some, the search improves on them, and never
/// answers worse.
#[must_use]
pub fn solve_from(problem: &Problem, settings: &Settings, given: &[Given]) -> Solution {
    solve_with(problem, settings, given, |_| ControlFlow::Continue(()))
}

/// [`solve_from`], telling `observe` where the search is after each iteration; it stops the
/// search early by breaking.
pub fn solve_with(
    problem: &Problem,
    settings: &Settings,
    given: &[Given],
    mut observe: impl FnMut(&Progress) -> ControlFlow<()>,
) -> Solution {
    let context = Context::new(problem);
    let mut random = Random::new(settings.seed);
    let mut first = Plan::given(problem, given);
    let jobs = std::mem::take(&mut first.unassigned);
    let mut quiet = Noise::new(&mut random, 0.0);
    Recreate::Regret.apply(&context, &mut first, jobs, &mut random, &mut quiet);
    let mut current = (first.cost(&context), first);
    let mut best = current.clone();

    let mut iterations = 0;
    let mut since = 0;
    // Nothing to do is done at once.
    let budget = if problem.jobs().is_empty() {
        0
    } else {
        settings.iterations
    };
    for iteration in 1..=budget {
        iterations = iteration;
        let ruin = Ruin::ALL[random.below(Ruin::ALL.len())];
        let recreate = if random.chance(BY_REGRET) {
            Recreate::Regret
        } else {
            Recreate::Best
        };
        let mut plan = current.1.clone();
        let blur = BLUR * context.dearest * random.unit().powi(2);
        let mut noise = Noise::new(&mut random, blur);
        let mut jobs = ruin.apply(&context, &mut plan, &mut random);
        jobs.append(&mut plan.unassigned);
        jobs.sort_unstable();
        jobs.dedup();
        recreate.apply(&context, &mut plan, jobs, &mut random, &mut noise);
        let cost = plan.cost(&context);

        if cost < best.0 - 1e-9 {
            best = (cost, plan.clone());
            since = 0;
        } else {
            since += 1;
        }
        let left = 1.0 - f64::from(iteration) / f64::from(settings.iterations);
        if cost <= best.0 + ALLOWANCE * left * best.1.driven() {
            current = (cost, plan);
        }
        let progress = Progress {
            iteration,
            best: best.0,
            current: current.0,
        };
        if observe(&progress).is_break() || settings.idle.is_some_and(|idle| since >= idle) {
            break;
        }
    }
    solution(problem, best.0, &best.1, iterations)
}

/// The itineraries of a plan.
fn solution(problem: &Problem, cost: f64, plan: &Plan, iterations: u32) -> Solution {
    let itineraries = plan
        .tours
        .iter()
        .filter(|tour| !tour.is_empty())
        .map(|tour| {
            let vehicle = &problem.vehicles()[tour.vehicle];
            let mut visits: Vec<Visit> = tour
                .activities
                .iter()
                .zip(&tour.times)
                .enumerate()
                .map(|(k, (activity, times))| Visit {
                    job: activity.job,
                    role: activity.role,
                    place: activity.stop(problem).place,
                    arrival: times.arrival,
                    start: times.start,
                    departure: times.departure,
                    load: tour.legs[k + 1],
                })
                .collect();
            // Waiting at the first stop is better done before leaving.
            let first = tour.times[0];
            let departure = vehicle.shift.open + (first.start - first.arrival);
            visits[0].arrival = first.start;
            Itinerary {
                vehicle: tour.vehicle,
                departure,
                arrival: tour.end,
                visits,
                travel: tour.travel,
                distance: tour.distance,
                cost: tour.cost,
            }
        })
        .collect();
    let mut unassigned = plan.unassigned.clone();
    unassigned.sort_unstable();
    Solution {
        itineraries,
        unassigned,
        cost,
        iterations,
    }
}
