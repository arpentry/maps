//! Recreates: ways to put jobs back into a solution, each where it costs least.
//!
//! Both insert one job at a time at the cheapest position any tour offers it. They differ
//! in the order. [`Recreate::Best`] takes the jobs in a random order. [`Recreate::Regret`]
//! takes first the job that can least afford to wait, so that the jobs with few good places
//! get them before the others fill them.

use crate::plan::{Context, Plan};
use crate::random::Random;
use crate::tour::Insertion;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Recreate {
    Best,
    Regret,
}

/// A blur over what insertions cost, drawn anew for every position weighed, so that the same
/// jobs taken out of the same plan do not always go back the same way.
#[derive(Debug)]
pub(crate) struct Noise {
    random: Random,
    amplitude: f64,
}

impl Noise {
    pub(crate) fn new(random: &mut Random, amplitude: f64) -> Self {
        Noise {
            random: Random::new(random.next()),
            amplitude,
        }
    }

    fn draw(&mut self) -> f64 {
        if self.amplitude > 0.0 {
            self.amplitude * self.random.unit()
        } else {
            0.0
        }
    }
}

impl Recreate {
    /// Puts `jobs` into `plan`, each where it costs least, and leaves undone those no tour
    /// can take.
    pub(crate) fn apply(
        self,
        context: &Context,
        plan: &mut Plan,
        mut jobs: Vec<usize>,
        random: &mut Random,
        noise: &mut Noise,
    ) {
        match self {
            Recreate::Best => {
                random.shuffle(&mut jobs);
                for job in jobs {
                    let best = plan
                        .candidates(context)
                        .into_iter()
                        .filter_map(|tour| {
                            plan.tours[tour]
                                .insertion(context.problem, job, &mut || noise.draw())
                                .map(|insertion| (tour, insertion))
                        })
                        .min_by(|a, b| a.1.cost.total_cmp(&b.1.cost));
                    match best {
                        Some((tour, insertion)) => {
                            plan.insert(context.problem, job, tour, insertion.position);
                        }
                        None => mark_undone(plan, job),
                    }
                }
            }
            Recreate::Regret => regret(context, plan, jobs, noise),
        }
    }
}

fn mark_undone(plan: &mut Plan, job: usize) {
    if !plan.unassigned.contains(&job) {
        plan.unassigned.push(job);
    }
}

/// Regret-2 insertion, the best insertion of each job into each tour kept between steps:
/// a step changes one tour, so only that tour's are weighed again.
fn regret(context: &Context, plan: &mut Plan, mut jobs: Vec<usize>, noise: &mut Noise) {
    let problem = context.problem;
    let tours = plan.tours.len();
    let mut candidate = vec![false; tours];
    for tour in plan.candidates(context) {
        candidate[tour] = true;
    }
    // For each pending job, its best insertion into each candidate tour.
    let mut table: Vec<Vec<Option<Insertion>>> = jobs
        .iter()
        .map(|&job| {
            (0..tours)
                .map(|tour| {
                    candidate[tour]
                        .then(|| plan.tours[tour].insertion(problem, job, &mut || noise.draw()))
                        .flatten()
                })
                .collect()
        })
        .collect();
    while !jobs.is_empty() {
        // What each job loses if its best tour fills up: what the second best adds to the
        // best's cost, and where one tour alone can take it, its only place.
        let mut chosen: Option<(f64, usize, usize, Insertion)> = None;
        for (row, offers) in table.iter().enumerate() {
            let mut offers: Vec<(usize, Insertion)> = offers
                .iter()
                .enumerate()
                .filter_map(|(tour, insertion)| Some((tour, (*insertion)?)))
                .collect();
            offers.sort_by(|a, b| a.1.cost.total_cmp(&b.1.cost));
            let Some(&(tour, best)) = offers.first() else {
                continue;
            };
            let regret = offers
                .get(1)
                .map_or(f64::INFINITY, |(_, second)| second.cost - best.cost);
            if chosen.is_none_or(|(held, ..)| regret > held) {
                chosen = Some((regret, row, tour, best));
            }
        }
        let Some((_, row, tour, insertion)) = chosen else {
            // No pending job fits anywhere: they all stay undone.
            for job in jobs {
                mark_undone(plan, job);
            }
            return;
        };
        let job = jobs.swap_remove(row);
        table.swap_remove(row);
        let was_empty = plan.tours[tour].is_empty();
        plan.insert(problem, job, tour, insertion.position);
        // The tour that changed is weighed again for every job still pending; and where it
        // was the empty tour of its class, the next empty one of that class takes its place
        // among the candidates.
        let mut weigh = vec![tour];
        if was_empty {
            let class = context.class[plan.tours[tour].vehicle];
            if let Some(next) = (0..tours).find(|&other| {
                plan.tours[other].is_empty() && context.class[plan.tours[other].vehicle] == class
            }) {
                candidate[next] = true;
                weigh.push(next);
            }
        }
        for tour in weigh {
            for (row, &job) in jobs.iter().enumerate() {
                table[row][tour] = plan.tours[tour].insertion(problem, job, &mut || noise.draw());
            }
        }
    }
}
