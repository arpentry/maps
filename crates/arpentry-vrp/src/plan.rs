//! A solution while it is searched: a tour per vehicle, and the jobs none of them does.
//!
//! And the [`Context`] every step of the search reads beside it: what the problem says once
//! it is looked at whole -- which jobs lie near which, which vehicles are alike, what
//! leaving a job undone costs.

use crate::problem::{Job, Problem, Stop, Task};
use crate::solve::Given;
use crate::tour::{Activity, Position, Role, Tour};

/// What the search reads of the problem beyond the problem itself, worked out once.
#[derive(Debug)]
pub(crate) struct Context<'a> {
    pub problem: &'a Problem,
    /// For each vehicle, the first vehicle exactly like it: an empty tour is tried once per
    /// class, since its alikes would answer the same.
    pub class: Vec<usize>,
    /// For each job, the others, nearest first.
    pub neighbours: Vec<Vec<usize>>,
    /// The cost of the dearest leg any vehicle could drive: the scale of the noise, and of
    /// the penalty for a job left undone.
    pub dearest: f64,
}

impl<'a> Context<'a> {
    pub(crate) fn new(problem: &'a Problem) -> Self {
        let vehicles = problem.vehicles();
        let class = (0..vehicles.len())
            .map(|vehicle| {
                (0..vehicle)
                    .find(|&other| vehicles[other] == vehicles[vehicle])
                    .unwrap_or(vehicle)
            })
            .collect();
        let jobs = problem.jobs();
        let neighbours = (0..jobs.len())
            .map(|job| {
                let mut others: Vec<(f64, usize)> = (0..jobs.len())
                    .filter(|&other| other != job)
                    .map(|other| (apart(problem, &jobs[job], &jobs[other]), other))
                    .collect();
                others.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                others.into_iter().map(|(_, other)| other).collect()
            })
            .collect();
        let matrix = problem.matrix();
        let mut longest = (0u32, 0u32);
        for from in 0..matrix.size() {
            for to in 0..matrix.size() {
                if let Some(time) = matrix.time(from, to) {
                    longest = (
                        longest.0.max(time),
                        longest.1.max(matrix.distance(from, to)),
                    );
                }
            }
        }
        let dearest = vehicles
            .iter()
            .map(|vehicle| {
                vehicle.costs.per_second * f64::from(longest.0)
                    + vehicle.costs.per_metre * f64::from(longest.1)
            })
            .fold(0.0, f64::max);
        Context {
            problem,
            class,
            neighbours,
            dearest,
        }
    }

    /// What leaving a job undone adds to a solution's cost: as much as the dearest plan
    /// there could be, every stop reached and every vehicle sent home by the dearest leg, so
    /// that no saving is ever worth a job.
    pub(crate) fn penalty(&self) -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "a count of stops and vehicles")]
        let legs = (2 * self.problem.jobs().len() + self.problem.vehicles().len()) as f64;
        let fixed: f64 = self
            .problem
            .vehicles()
            .iter()
            .map(|vehicle| vehicle.costs.fixed)
            .sum();
        legs * self.dearest.max(1.0) + fixed
    }
}

/// How far apart two jobs are, in the time between their stops both ways, averaged: what
/// "near" means to the ruins that take out jobs near each other.
fn apart(problem: &Problem, a: &Job, b: &Job) -> f64 {
    let stops = |job: &'_ Job| -> Vec<Stop> {
        match &job.task {
            Task::Service { stop, .. } => vec![*stop],
            Task::Shipment {
                pickup, delivery, ..
            } => vec![*pickup, *delivery],
        }
    };
    let matrix = problem.matrix();
    let (a, b) = (stops(a), stops(b));
    let mut sum = 0.0;
    for x in &a {
        for y in &b {
            let there = matrix
                .time(x.place, y.place)
                .map_or(f64::MAX / 8.0, f64::from);
            let back = matrix
                .time(y.place, x.place)
                .map_or(f64::MAX / 8.0, f64::from);
            sum += f64::midpoint(there, back);
        }
    }
    #[expect(clippy::cast_precision_loss, reason = "at most four pairs")]
    let pairs = (a.len() * b.len()) as f64;
    sum / pairs
}

/// A solution under search.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    /// One per vehicle, in the problem's order, empty where the vehicle stays put.
    pub tours: Vec<Tour>,
    /// The jobs no tour does.
    pub unassigned: Vec<usize>,
    /// For each job, the tour that does it.
    pub assigned: Vec<Option<usize>>,
}

impl Plan {
    /// Every vehicle idle and every job undone.
    pub(crate) fn new(problem: &Problem) -> Self {
        Plan {
            tours: (0..problem.vehicles().len())
                .map(|vehicle| Tour::new(problem, vehicle))
                .collect(),
            unassigned: (0..problem.jobs().len()).collect(),
            assigned: vec![None; problem.jobs().len()],
        }
    }

    /// The tours `given` say, each in its order as far as it keeps every window, shift and
    /// capacity; the jobs they leave out, or that would break one, undone.
    ///
    /// A shipment is given twice in its tour, its pickup then its delivery; one given once,
    /// or whose delivery would not fit, is left undone whole. A job given in two tours is
    /// taken in the first.
    pub(crate) fn given(problem: &Problem, given: &[Given]) -> Self {
        let mut plan = Plan::new(problem);
        for tour in given {
            let Some(index) = plan.tours.iter().position(|t| t.vehicle == tour.vehicle) else {
                continue;
            };
            for &job in &tour.jobs {
                let Some(task) = problem.jobs().get(job).map(|job| &job.task) else {
                    continue;
                };
                let held = plan.assigned[job];
                let role = match (task, held) {
                    (Task::Service { .. }, None) => Role::Service,
                    (Task::Shipment { .. }, None) => Role::Pickup,
                    (Task::Shipment { .. }, Some(at))
                        if at == index
                            && plan.tours[index]
                                .activities
                                .iter()
                                .filter(|activity| activity.job == job)
                                .count()
                                == 1 =>
                    {
                        Role::Delivery
                    }
                    _ => continue,
                };
                if plan.tours[index].append(problem, Activity { job, role }) {
                    plan.assigned[job] = Some(index);
                } else if role == Role::Delivery {
                    plan.remove(problem, job);
                }
            }
        }
        // A pickup whose delivery never came.
        for job in 0..problem.jobs().len() {
            if let Some(index) = plan.assigned[job] {
                let stops = plan.tours[index]
                    .activities
                    .iter()
                    .filter(|activity| activity.job == job)
                    .count();
                if matches!(problem.jobs()[job].task, Task::Shipment { .. }) && stops < 2 {
                    plan.remove(problem, job);
                }
            }
        }
        plan.unassigned = (0..problem.jobs().len())
            .filter(|&job| plan.assigned[job].is_none())
            .collect();
        plan
    }

    /// What the tours cost.
    pub(crate) fn driven(&self) -> f64 {
        self.tours.iter().map(|tour| tour.cost).sum()
    }

    /// What the solution costs: its tours, and the penalty of every job left undone.
    pub(crate) fn cost(&self, context: &Context) -> f64 {
        #[expect(clippy::cast_precision_loss, reason = "a count of jobs")]
        let undone = self.unassigned.len() as f64 * context.penalty();
        self.driven() + undone
    }

    /// The tours a job may be tried in: every tour with a stop, and the first empty tour of
    /// each class of vehicles.
    pub(crate) fn candidates(&self, context: &Context) -> Vec<usize> {
        let mut tried = Vec::new();
        let mut candidates = Vec::new();
        for (index, tour) in self.tours.iter().enumerate() {
            if !tour.is_empty() {
                candidates.push(index);
            } else if !tried.contains(&context.class[tour.vehicle]) {
                tried.push(context.class[tour.vehicle]);
                candidates.push(index);
            }
        }
        candidates
    }

    /// Adds a job to a tour, at a position that tour found for it.
    pub(crate) fn insert(
        &mut self,
        problem: &Problem,
        job: usize,
        tour: usize,
        position: Position,
    ) {
        self.tours[tour].insert(problem, job, position);
        self.assigned[job] = Some(tour);
        self.unassigned.retain(|&other| other != job);
    }

    /// Takes a job out of its tour, and leaves it undone, with any other the tour cannot
    /// reach without it.
    pub(crate) fn remove(&mut self, problem: &Problem, job: usize) {
        if let Some(tour) = self.assigned[job] {
            for job in self.tours[tour].remove(problem, job) {
                self.assigned[job] = None;
                self.unassigned.push(job);
            }
        }
    }
}
