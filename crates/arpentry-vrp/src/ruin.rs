//! Ruins: ways to take some jobs out of a solution, for a recreate to put back.
//!
//! What a ruin takes out decides what the recreate can change, so each takes out jobs that
//! belong together in some sense: anywhere ([`Ruin::Random`]), near one another
//! ([`Ruin::Radial`]), where they cost the most ([`Ruin::Worst`]), or in runs along a few
//! tours near one another ([`Ruin::Strings`]).

use crate::plan::{Context, Plan};
use crate::random::Random;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ruin {
    /// Jobs drawn at random.
    Random,
    /// A job drawn at random and its nearest neighbours.
    Radial,
    /// The jobs whose removal saves the most, one at a time, each saving counted for a share
    /// of it drawn at random: the worst usually go, and not always the same.
    Worst,
    /// A run of consecutive stops from each of a few tours near a job drawn at random: the
    /// *slack induction by string removals* of Christiaens and Vanden Berghe.
    Strings,
}

impl Ruin {
    pub(crate) const ALL: [Ruin; 4] = [Ruin::Random, Ruin::Radial, Ruin::Worst, Ruin::Strings];
}

/// The most jobs a ruin takes out of `jobs`; it takes out any number up to that, as likely
/// one as another, since a small hole is soon filled and a large one lets tours be redrawn.
/// The bound keeps an iteration on a large problem as long as on one of a hundred jobs.
fn most(jobs: usize) -> usize {
    (jobs * 2 / 5).clamp(1, 40)
}

/// The longest run a string ruin takes out of one tour, and the most tours it takes runs
/// from.
const STRING: usize = 10;
const STRING_TOURS: usize = 4;

impl Ruin {
    /// Takes some jobs out of `plan`, and returns them.
    pub(crate) fn apply(
        self,
        context: &Context,
        plan: &mut Plan,
        random: &mut Random,
    ) -> Vec<usize> {
        let problem = context.problem;
        let assigned: Vec<usize> = (0..problem.jobs().len())
            .filter(|&job| plan.assigned[job].is_some())
            .collect();
        if assigned.is_empty() {
            return Vec::new();
        }
        let count = random
            .between(1, most(problem.jobs().len()))
            .min(assigned.len());
        let mut removed = Vec::with_capacity(count);
        match self {
            Ruin::Random => {
                let mut jobs = assigned;
                random.shuffle(&mut jobs);
                removed.extend_from_slice(&jobs[..count]);
            }
            Ruin::Radial => {
                let seed = random.below(problem.jobs().len());
                let near = std::iter::once(seed).chain(context.neighbours[seed].iter().copied());
                removed.extend(near.filter(|&job| plan.assigned[job].is_some()).take(count));
            }
            Ruin::Worst => {
                for _ in 0..count {
                    let worst = (0..problem.jobs().len())
                        .filter_map(|job| {
                            let tour = plan.assigned[job]?;
                            Some((plan.tours[tour].saving(problem, job) * random.unit(), job))
                        })
                        .max_by(|a, b| a.0.total_cmp(&b.0));
                    let Some((_, job)) = worst else { break };
                    plan.remove(problem, job);
                    removed.push(job);
                }
                return removed;
            }
            Ruin::Strings => return strings(context, plan, random, count, &assigned),
        }
        for &job in &removed {
            plan.remove(problem, job);
        }
        removed
    }
}

/// Takes runs of consecutive stops out of the tours that do a job drawn at random and its
/// neighbours, a run per tour, until `count` jobs are out or as many tours as drawn have
/// given one.
fn strings(
    context: &Context,
    plan: &mut Plan,
    random: &mut Random,
    count: usize,
    assigned: &[usize],
) -> Vec<usize> {
    let problem = context.problem;
    let busy = plan.tours.iter().filter(|tour| !tour.is_empty()).count();
    let tours = random.between(1, STRING_TOURS.min(busy));
    let seed = assigned[random.below(assigned.len())];
    let mut ruined: Vec<usize> = Vec::new();
    let mut removed: Vec<usize> = Vec::new();
    for job in std::iter::once(seed).chain(context.neighbours[seed].iter().copied()) {
        if ruined.len() >= tours || removed.len() >= count {
            break;
        }
        let Some(tour) = plan.assigned[job] else {
            continue;
        };
        if ruined.contains(&tour) {
            continue;
        }
        ruined.push(tour);
        let activities = &plan.tours[tour].activities;
        let at = activities
            .iter()
            .position(|activity| activity.job == job)
            .expect("a job's tour holds it");
        let length = random.between(1, STRING.min(activities.len()));
        // A run of `length` that holds the job, anywhere it fits in the tour.
        let first = random.between(
            at.saturating_sub(length - 1),
            at.min(activities.len() - length),
        );
        let mut run: Vec<usize> = activities[first..first + length]
            .iter()
            .map(|activity| activity.job)
            .collect();
        run.dedup();
        for job in run {
            if plan.assigned[job].is_some() {
                plan.remove(problem, job);
                removed.push(job);
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ruin_takes_something_out_and_never_half() {
        assert_eq!(most(1), 1);
        assert_eq!(most(10), 4);
        assert_eq!(most(1000), 40);
    }
}
