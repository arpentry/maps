//! A vehicle's tour, and what it would cost to add a job to it.
//!
//! A tour keeps, beside its stops, what the solver asks of it over and over: when each stop
//! starts, the latest it could start without making a later one late, and the load on every
//! leg with the most carried before and after it. With them, whether a stop fits between two others, and what it adds, is answered from the two
//! neighbours alone, without walking the tour; the tour is walked once, when it changes.

use crate::problem::{Job, Load, Problem, Stop, Task, Vehicle};

/// Which of its job's stops an activity is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The one stop of a service.
    Service,
    /// Where a shipment is picked up.
    Pickup,
    /// Where it is delivered.
    Delivery,
}

/// A stop of a tour: a job, and which of its stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Activity {
    pub job: usize,
    pub role: Role,
}

impl Activity {
    pub(crate) fn stop(self, problem: &Problem) -> &Stop {
        match (&problem.jobs()[self.job].task, self.role) {
            (Task::Service { stop, .. }, _) => stop,
            (Task::Shipment { pickup, .. }, Role::Pickup) => pickup,
            (Task::Shipment { delivery, .. }, _) => delivery,
        }
    }

    /// What the vehicle carries more after the stop than before it, as `(more, less)`:
    /// loads are counted from zero up, so a change is kept as two amounts that are never
    /// negative.
    fn change(self, problem: &Problem) -> (Load, Load) {
        match (&problem.jobs()[self.job].task, self.role) {
            (
                Task::Service {
                    delivery, pickup, ..
                },
                _,
            ) => (*pickup, *delivery),
            (Task::Shipment { amount, .. }, Role::Pickup) => (*amount, Load::ZERO),
            (Task::Shipment { amount, .. }, _) => (Load::ZERO, *amount),
        }
    }

    /// What the vehicle must carry from its start for this stop: a service's delivery.
    fn loaded(self, problem: &Problem) -> Load {
        match &problem.jobs()[self.job].task {
            Task::Service { delivery, .. } => *delivery,
            Task::Shipment { .. } => Load::ZERO,
        }
    }
}

/// When a stop is reached, when the work there starts, and when the vehicle leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Times {
    pub arrival: u32,
    pub start: u32,
    pub departure: u32,
}

/// Where in a tour a job would go: before which of its present stops each of the job's own
/// stops goes. A shipment's delivery goes at or after its pickup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    Service(usize),
    Shipment { pickup: usize, delivery: usize },
}

/// A way to add a job to a tour, and what it adds to the tour's cost.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Insertion {
    pub cost: f64,
    pub position: Position,
}

/// A vehicle's tour: its stops in order, and its states.
#[derive(Debug, Clone)]
pub(crate) struct Tour {
    pub vehicle: usize,
    pub activities: Vec<Activity>,
    /// One per activity.
    pub times: Vec<Times>,
    /// The latest each activity may start for every later one to keep its window, then the
    /// latest the vehicle may reach its end (leave its last stop, for a tour that ends
    /// there). One more than the activities.
    latest: Vec<u32>,
    /// The load on the leg into each activity, then on the leg into the end.
    pub legs: Vec<Load>,
    /// The most carried on any leg up to each one, and from each one on. Never more than
    /// the vehicle's capacity: what is added is compared with the room left, and never
    /// added first, since two loads that fit can add up to more than an `i32` holds.
    before: Vec<Load>,
    after: Vec<Load>,
    /// When the vehicle reaches its end, or leaves its last stop.
    pub end: u32,
    /// Seconds driven, metres covered, and what the tour costs, its fixed cost included.
    /// All nothing while it has no stop: the vehicle stays where it is.
    pub travel: u32,
    pub distance: u64,
    pub cost: f64,
}

/// What a leg costs a vehicle: its time and distance at the vehicle's rates.
fn leg(problem: &Problem, vehicle: &Vehicle, from: usize, to: Option<usize>) -> Option<f64> {
    let Some(to) = to else {
        return Some(0.0);
    };
    let time = problem.matrix().time(from, to)?;
    Some(
        vehicle.costs.per_second * f64::from(time)
            + vehicle.costs.per_metre * f64::from(problem.matrix().distance(from, to)),
    )
}

/// What a vehicle costs once it leaves, beyond what its stops add: its fixed cost, and the
/// way from its start to its end, which [`added`] takes to be driven already.
fn sending(problem: &Problem, vehicle: &Vehicle) -> f64 {
    vehicle.costs.fixed + leg(problem, vehicle, vehicle.start, vehicle.end).unwrap_or(0.0)
}

/// Seconds from a place to another, or to wherever a tour ends: nothing, where it ends at
/// its last stop.
fn time(problem: &Problem, from: usize, to: Option<usize>) -> Option<u32> {
    to.map_or(Some(0), |to| problem.matrix().time(from, to))
}

impl Tour {
    /// The empty tour of a vehicle.
    pub(crate) fn new(problem: &Problem, vehicle: usize) -> Self {
        let mut tour = Tour {
            vehicle,
            activities: Vec::new(),
            times: Vec::new(),
            latest: Vec::new(),
            legs: Vec::new(),
            before: Vec::new(),
            after: Vec::new(),
            end: 0,
            travel: 0,
            distance: 0,
            cost: 0.0,
        };
        tour.update(problem)
            .expect("a tour without stops has none it cannot reach");
        tour
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.activities.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.activities.len()
    }

    /// Recomputes the states after the activities changed: one walk forward for the times
    /// and loads, one backward for the latest starts.
    ///
    /// `Err` where the tour cannot be driven: the first job whose stop has no way to it or
    /// would start after its window, or the last job where the vehicle cannot then reach
    /// its end within its shift. The states are of no use until the activities change again.
    fn update(&mut self, problem: &Problem) -> Result<(), usize> {
        let vehicle = &problem.vehicles()[self.vehicle];
        let n = self.activities.len();

        self.legs.clear();
        let loaded = self
            .activities
            .iter()
            .fold(Load::ZERO, |load, activity| load + activity.loaded(problem));
        self.legs.push(loaded);
        for activity in &self.activities {
            let (more, less) = activity.change(problem);
            let last = *self.legs.last().expect("a first leg");
            self.legs.push(last - less + more);
        }
        self.before.clear();
        let mut most = Load::ZERO;
        for &load in &self.legs {
            most = most.max(load);
            self.before.push(most);
        }
        self.after.clear();
        self.after.resize(n + 1, Load::ZERO);
        let mut most = Load::ZERO;
        for k in (0..=n).rev() {
            most = most.max(self.legs[k]);
            self.after[k] = most;
        }

        self.times.clear();
        let (mut place, mut departure) = (vehicle.start, vehicle.shift.open);
        let (mut travel, mut distance, mut cost) = (0u32, 0u64, 0.0);
        for activity in &self.activities {
            let stop = activity.stop(problem);
            let time = problem
                .matrix()
                .time(place, stop.place)
                .ok_or(activity.job)?;
            let arrival = departure.saturating_add(time);
            let start = arrival.max(stop.window.open);
            if start > stop.window.close {
                return Err(activity.job);
            }
            departure = start.saturating_add(stop.duration);
            self.times.push(Times {
                arrival,
                start,
                departure,
            });
            travel = travel.saturating_add(time);
            distance += u64::from(problem.matrix().distance(place, stop.place));
            cost += leg(problem, vehicle, place, Some(stop.place)).expect("a way");
            place = stop.place;
        }
        if let Some(last) = self.activities.last() {
            let home = time(problem, place, vehicle.end).ok_or(last.job)?;
            departure = departure.saturating_add(home);
            if departure > vehicle.shift.close {
                return Err(last.job);
            }
            travel = travel.saturating_add(home);
            if let Some(end) = vehicle.end {
                distance += u64::from(problem.matrix().distance(place, end));
            }
            cost += leg(problem, vehicle, place, vehicle.end).expect("a way");
            cost += vehicle.costs.fixed;
        }
        self.end = departure;
        self.travel = travel;
        self.distance = distance;
        self.cost = cost;

        self.latest.clear();
        self.latest.resize(n + 1, 0);
        self.latest[n] = vehicle.shift.close;
        for k in (0..n).rev() {
            let stop = self.activities[k].stop(problem);
            let next = self.place_at(problem, k + 1);
            let time = time(problem, stop.place, next).expect("a way");
            self.latest[k] = stop
                .window
                .close
                .min(self.latest[k + 1].saturating_sub(time.saturating_add(stop.duration)));
        }
        Ok(())
    }

    /// Where the vehicle is before position `k`, and when it leaves: its start, or the stop
    /// before.
    fn leaving(&self, problem: &Problem, k: usize) -> (usize, u32) {
        if k == 0 {
            let vehicle = &problem.vehicles()[self.vehicle];
            (vehicle.start, vehicle.shift.open)
        } else {
            (
                self.activities[k - 1].stop(problem).place,
                self.times[k - 1].departure,
            )
        }
    }

    /// The place at position `k`: a stop, or the end, `None` for a tour that ends at its
    /// last stop.
    fn place_at(&self, problem: &Problem, k: usize) -> Option<usize> {
        match self.activities.get(k) {
            Some(activity) => Some(activity.stop(problem).place),
            None => problem.vehicles()[self.vehicle].end,
        }
    }

    /// The cheapest way to add `job` to this tour that keeps every window and the capacity,
    /// each way's cost raised by what `noise` adds to it; `None` where there is none.
    pub(crate) fn insertion(
        &self,
        problem: &Problem,
        job: usize,
        noise: &mut impl FnMut() -> f64,
    ) -> Option<Insertion> {
        let vehicle = &problem.vehicles()[self.vehicle];
        let Job { task, skills } = &problem.jobs()[job];
        if !vehicle.skills.cover(*skills) {
            return None;
        }
        let sending = if self.is_empty() {
            sending(problem, vehicle)
        } else {
            0.0
        };
        let best = match task {
            Task::Service {
                stop,
                delivery,
                pickup,
            } => self.service(problem, stop, *delivery, *pickup, noise),
            Task::Shipment {
                pickup,
                delivery,
                amount,
            } => self.shipment(problem, pickup, delivery, *amount, noise),
        }?;
        Some(Insertion {
            cost: best.cost + sending,
            ..best
        })
    }

    /// Whether the vehicle can carry `delivery` more on every leg up to position `k`, and
    /// `pickup` more on every leg from there on.
    fn has_room(&self, vehicle: &Vehicle, k: usize, delivery: Load, pickup: Load) -> bool {
        delivery.fits(vehicle.capacity - self.before[k])
            && pickup.fits(vehicle.capacity - self.after[k])
    }

    fn service(
        &self,
        problem: &Problem,
        stop: &Stop,
        delivery: Load,
        pickup: Load,
        noise: &mut impl FnMut() -> f64,
    ) -> Option<Insertion> {
        let vehicle = &problem.vehicles()[self.vehicle];
        let mut best: Option<Insertion> = None;
        for k in 0..=self.len() {
            // What is delivered here rides every leg before; what is picked up, every leg
            // after.
            if !self.has_room(vehicle, k, delivery, pickup) {
                continue;
            }
            let (previous, departure) = self.leaving(problem, k);
            let next = self.place_at(problem, k);
            let (Some(there), Some(onward)) = (
                problem.matrix().time(previous, stop.place),
                time(problem, stop.place, next),
            ) else {
                continue;
            };
            let start = departure.saturating_add(there).max(stop.window.open);
            if start > stop.window.close
                || start.saturating_add(stop.duration).saturating_add(onward) > self.latest[k]
            {
                continue;
            }
            let cost = added(problem, vehicle, previous, stop.place, next) + noise();
            if best.is_none_or(|best| cost < best.cost) {
                best = Some(Insertion {
                    cost,
                    position: Position::Service(k),
                });
            }
        }
        best
    }

    fn shipment(
        &self,
        problem: &Problem,
        pickup: &Stop,
        delivery: &Stop,
        amount: Load,
        noise: &mut impl FnMut() -> f64,
    ) -> Option<Insertion> {
        let vehicle = &problem.vehicles()[self.vehicle];
        let n = self.len();
        let mut best: Option<Insertion> = None;
        for i in 0..=n {
            let (previous, departure) = self.leaving(problem, i);
            let Some(there) = problem.matrix().time(previous, pickup.place) else {
                continue;
            };
            let start = departure.saturating_add(there).max(pickup.window.open);
            if start > pickup.window.close {
                continue;
            }
            let picked = added(
                problem,
                vehicle,
                previous,
                pickup.place,
                self.place_at(problem, i),
            );
            // The vehicle walks on from the pickup, through the stops after it with their
            // times as the pickup delays them, trying the delivery before each.
            let (mut place, mut leaving) = (pickup.place, start.saturating_add(pickup.duration));
            let mut carried = Load::ZERO;
            for j in i..=n {
                // The amount rides every leg from the pickup to the delivery.
                carried = carried.max(self.legs[j]);
                if !amount.fits(vehicle.capacity - carried) {
                    break;
                }
                let next = self.place_at(problem, j);
                if let (Some(there), Some(onward)) = (
                    problem.matrix().time(place, delivery.place),
                    time(problem, delivery.place, next),
                ) {
                    let start = leaving.saturating_add(there).max(delivery.window.open);
                    if start <= delivery.window.close
                        && start
                            .saturating_add(delivery.duration)
                            .saturating_add(onward)
                            <= self.latest[j]
                    {
                        let cost = if j == i {
                            // Both between the same two neighbours, one after the other.
                            added(problem, vehicle, previous, pickup.place, next)
                                + added(problem, vehicle, pickup.place, delivery.place, next)
                        } else {
                            let (before, _) = self.leaving(problem, j);
                            picked + added(problem, vehicle, before, delivery.place, next)
                        } + noise();
                        if best.is_none_or(|best| cost < best.cost) {
                            best = Some(Insertion {
                                cost,
                                position: Position::Shipment {
                                    pickup: i,
                                    delivery: j,
                                },
                            });
                        }
                    }
                }
                if j == n {
                    break;
                }
                // On to the stop at `j`, later than before by what the pickup took.
                let stop = self.activities[j].stop(problem);
                let Some(time) = problem.matrix().time(place, stop.place) else {
                    break;
                };
                let start = leaving.saturating_add(time).max(stop.window.open);
                if start > stop.window.close {
                    break;
                }
                (place, leaving) = (stop.place, start.saturating_add(stop.duration));
            }
        }
        best
    }

    /// Adds an activity at the end of the tour, before its end, if the tour still keeps
    /// every window, its shift and the capacity with it; returns whether it did. How a tour
    /// someone else ordered is taken in: in their order, as far as it holds.
    pub(crate) fn append(&mut self, problem: &Problem, activity: Activity) -> bool {
        let vehicle = &problem.vehicles()[self.vehicle];
        let (more, _) = activity.change(problem);
        if !vehicle.skills.cover(problem.jobs()[activity.job].skills)
            || !self.has_room(vehicle, self.len(), activity.loaded(problem), more)
        {
            return false;
        }
        self.activities.push(activity);
        let kept = self.update(problem).is_ok();
        if !kept {
            self.activities.pop();
            self.update(problem).expect("the tour as it was");
        }
        kept
    }

    /// Adds a job where `position` says. The caller has checked that it fits.
    pub(crate) fn insert(&mut self, problem: &Problem, job: usize, position: Position) {
        match position {
            Position::Service(k) => self.activities.insert(
                k,
                Activity {
                    job,
                    role: Role::Service,
                },
            ),
            Position::Shipment { pickup, delivery } => {
                self.activities.insert(
                    delivery,
                    Activity {
                        job,
                        role: Role::Delivery,
                    },
                );
                self.activities.insert(
                    pickup,
                    Activity {
                        job,
                        role: Role::Pickup,
                    },
                );
            }
        }
        self.update(problem)
            .expect("an insertion keeps every way and window");
    }

    /// Takes a job's stops out of the tour, and returns the jobs taken out: that one, and
    /// any that cannot be reached without it. A stop can be on the only way to the next, or
    /// on a faster one than the way past it: a matrix need not keep to the triangle
    /// inequality, and one of rounded seconds breaks it by a second.
    pub(crate) fn remove(&mut self, problem: &Problem, job: usize) -> Vec<usize> {
        let mut removed = vec![job];
        self.activities.retain(|activity| activity.job != job);
        while let Err(stranded) = self.update(problem) {
            removed.push(stranded);
            self.activities.retain(|activity| activity.job != stranded);
        }
        removed
    }

    /// What the tour would save without `job`: the legs into and out of each of its stops,
    /// against the leg that would join their neighbours, and what sending the vehicle costs
    /// where it is the tour's only job. An estimate where a shipment's two stops are next to each other.
    pub(crate) fn saving(&self, problem: &Problem, job: usize) -> f64 {
        let vehicle = &problem.vehicles()[self.vehicle];
        let mut saving = 0.0;
        for (k, activity) in self.activities.iter().enumerate() {
            if activity.job != job {
                continue;
            }
            let (previous, _) = self.leaving(problem, k);
            let next = self.place_at(problem, k + 1);
            saving += added(
                problem,
                vehicle,
                previous,
                activity.stop(problem).place,
                next,
            );
        }
        if self.activities.iter().all(|activity| activity.job == job) {
            saving += sending(problem, vehicle);
        }
        saving
    }
}

/// What a stop at `place` adds between `previous` and `next`.
fn added(
    problem: &Problem,
    vehicle: &Vehicle,
    previous: usize,
    place: usize,
    next: Option<usize>,
) -> f64 {
    leg(problem, vehicle, previous, Some(place)).unwrap_or(f64::INFINITY)
        + leg(problem, vehicle, place, next).unwrap_or(f64::INFINITY)
        - leg(problem, vehicle, previous, next).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::problem::{Costs, Matrix, Skills, Vehicle, Window};

    /// Places on a line, a second apart, the vehicle starting and ending at place 0.
    fn line(places: usize, jobs: Vec<Job>, capacity: i32) -> Problem {
        let places32 = u32::try_from(places).unwrap();
        let times = (0..places32).flat_map(|a| (0..places32).map(move |b| Some(a.abs_diff(b))));
        let vehicle = Vehicle {
            start: 0,
            end: Some(0),
            shift: Window::ALWAYS,
            capacity: Load::new(&[capacity]).unwrap(),
            skills: Skills::default(),
            costs: Costs::default(),
        };
        Problem::new(jobs, vec![vehicle], Matrix::new(places, times).unwrap()).unwrap()
    }

    fn service(place: usize, window: Window, delivery: i32) -> Job {
        Job {
            task: Task::Service {
                stop: Stop {
                    place,
                    duration: 0,
                    window,
                },
                delivery: Load::new(&[delivery]).unwrap(),
                pickup: Load::ZERO,
            },
            skills: Skills::default(),
        }
    }

    fn quiet() -> f64 {
        0.0
    }

    #[test]
    fn a_service_goes_where_it_adds_least() {
        let problem = line(
            6,
            vec![
                service(2, Window::ALWAYS, 0),
                service(5, Window::ALWAYS, 0),
                service(3, Window::ALWAYS, 0),
            ],
            0,
        );
        let mut tour = Tour::new(&problem, 0);
        for job in 0..2 {
            let insertion = tour.insertion(&problem, job, &mut quiet).unwrap();
            tour.insert(&problem, job, insertion.position);
        }
        assert!((tour.cost - 10.0).abs() < 1e-9);
        let insertion = tour.insertion(&problem, 2, &mut quiet).unwrap();
        assert!((insertion.cost - 0.0).abs() < 1e-9);
        tour.insert(&problem, 2, insertion.position);
        // Out to 5 and back passes 2 and 3 whichever way they are taken.
        assert_eq!(tour.len(), 3);
        assert!((tour.cost - 10.0).abs() < 1e-9);
    }

    #[test]
    fn a_window_or_the_capacity_rules_out_a_position() {
        // The job at 5 must start by 5, so the one at 4, which takes a second, cannot come
        // before it on the way out, and comes on the way back.
        let mut slow = service(4, Window::ALWAYS, 1);
        if let Task::Service { stop, .. } = &mut slow.task {
            stop.duration = 1;
        }
        let problem = line(
            6,
            vec![
                service(5, Window { open: 0, close: 5 }, 1),
                slow,
                service(1, Window::ALWAYS, 1),
            ],
            2,
        );
        let mut tour = Tour::new(&problem, 0);
        let insertion = tour.insertion(&problem, 0, &mut quiet).unwrap();
        tour.insert(&problem, 0, insertion.position);
        let insertion = tour.insertion(&problem, 1, &mut quiet).unwrap();
        assert_eq!(insertion.position, Position::Service(1));
        tour.insert(&problem, 1, insertion.position);
        assert_eq!(tour.times[0].start, 5);
        // A third delivery would load three on a vehicle that carries two.
        assert!(tour.insertion(&problem, 2, &mut quiet).is_none());
    }

    #[test]
    fn a_shipment_is_picked_up_before_it_is_delivered() {
        let shipment = Job {
            task: Task::Shipment {
                pickup: Stop {
                    place: 4,
                    duration: 0,
                    window: Window::ALWAYS,
                },
                delivery: Stop {
                    place: 2,
                    duration: 0,
                    window: Window::ALWAYS,
                },
                amount: Load::new(&[1]).unwrap(),
            },
            skills: Skills::default(),
        };
        let problem = line(6, vec![service(3, Window::ALWAYS, 0), shipment], 1);
        let mut tour = Tour::new(&problem, 0);
        let insertion = tour.insertion(&problem, 0, &mut quiet).unwrap();
        tour.insert(&problem, 0, insertion.position);
        let insertion = tour.insertion(&problem, 1, &mut quiet).unwrap();
        assert!((insertion.cost - 2.0).abs() < 1e-9);
        tour.insert(&problem, 1, insertion.position);
        let roles: Vec<(usize, Role)> = tour
            .activities
            .iter()
            .map(|activity| (activity.stop(&problem).place, activity.role))
            .collect();
        assert_eq!(
            roles,
            [(4, Role::Pickup), (3, Role::Service), (2, Role::Delivery)]
        );
        assert!((tour.cost - 8.0).abs() < 1e-9);
        assert!((tour.saving(&problem, 1) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_stop_that_cannot_be_reached_without_another_leaves_the_tour_with_it() {
        // Place 2 is a second beyond place 1, and from the depot itself has no way, or a
        // slow one that arrives after its window.
        for direct in [None, Some(10)] {
            let times = [
                [Some(0), Some(1), direct],
                [Some(1), Some(0), Some(1)],
                [Some(1), Some(1), Some(0)],
            ];
            let problem = Problem::new(
                vec![
                    service(1, Window::ALWAYS, 0),
                    service(2, Window { open: 0, close: 5 }, 0),
                ],
                line(3, Vec::new(), 0).vehicles().to_vec(),
                Matrix::new(3, times.into_iter().flatten()).unwrap(),
            )
            .unwrap();
            let mut tour = Tour::new(&problem, 0);
            tour.insert(&problem, 0, Position::Service(0));
            tour.insert(&problem, 1, Position::Service(1));
            assert_eq!(tour.remove(&problem, 0), [0, 1]);
            assert!(tour.is_empty());
        }
    }
}
