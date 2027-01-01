//! A problem as JSON, and its solution.
//!
//! The JSON names places by location -- two numbers, longitude and latitude to the
//! command line and the Worker -- and a [`Problem`] by index into a matrix. A [`Request`]
//! is the bridge: it lists the distinct locations, the caller measures the travel between
//! them however it can, and the request turns the matrix into the problem. Nothing here
//! knows what a location means, only that two equal ones are one place.
//!
//! ```json
//! { "vehicles": [{ "id": "van", "start": [6.63, 46.52], "capacity": [8],
//!                  "shift": [28800, 61200], "count": 2 }],
//!   "jobs": [{ "id": "a", "location": [6.64, 46.51], "duration": 300,
//!              "window": [32400, 39600], "delivery": [2] }],
//!   "shipments": [{ "id": "s", "amount": [1],
//!                   "pickup": { "location": [6.62, 46.52] },
//!                   "delivery": { "location": [6.65, 46.53] } }],
//!   "iterations": 2000, "seed": 0 }
//! ```
//!
//! `initial` names tours to start from, each a vehicle's id and its jobs' ids in order, a
//! shipment's twice: `"initial": [{ "vehicle": "van-1", "jobs": ["a", "s", "s"] }]`. With
//! `"iterations": 0` the answer is those tours timed, with the jobs they leave out inserted
//! where they cost least, and nothing reordered: what a page sends after the reader edits a
//! plan.
//!
//! Times are seconds from whatever origin the request counts from, durations seconds.
//! Every field but the ids and locations has a default: a vehicle returns to its start
//! unless it names an `end` or is `open`, works at any time, carries anything, and costs a
//! second for each second it drives.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::problem::{
    Costs, DIMENSIONS, Job, Load, Matrix, Problem, ProblemError, Skills, Stop, Task, Vehicle,
    Window,
};
use crate::solve::{Given, Settings, Solution};
use crate::tour::Role;

/// What can be wrong with a request.
#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error("not a problem: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0} counts more than {DIMENSIONS} quantities")]
    Dimensions(String),
    #[error("more than 64 skills are named")]
    Skills,
    #[error("a fleet is {MOST_VEHICLES} vehicles at most")]
    Fleet,
    #[error("the matrix covers {0} places, not the {1} the request names")]
    Matrix(usize, usize),
    #[error(transparent)]
    Problem(#[from] ProblemError),
    #[error("an initial tour names {0}, which the problem does not")]
    Unknown(String),
}

/// The most vehicles a request may count. A vehicle written once can ask for any number of
/// itself, and the search keeps a tour for each, so without a bound a request of a hundred
/// bytes would take all the memory there is.
const MOST_VEHICLES: usize = 1000;

/// A location: two numbers the caller's matrix knows a place by.
pub type Location = [f64; 2];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct VehicleSpec {
    id: String,
    start: Location,
    end: Option<Location>,
    #[serde(default)]
    open: bool,
    shift: Option<[u32; 2]>,
    capacity: Option<Vec<i32>>,
    #[serde(default)]
    skills: Vec<String>,
    #[serde(default)]
    costs: CostsSpec,
    #[serde(default = "one")]
    count: usize,
}

fn one() -> usize {
    1
}

/// What a vehicle costs: once if it leaves, per second it drives, per metre it covers.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CostsSpec {
    #[serde(default)]
    fixed: f64,
    #[serde(default = "unit")]
    time: f64,
    #[serde(default)]
    distance: f64,
}

fn unit() -> f64 {
    1.0
}

impl Default for CostsSpec {
    fn default() -> Self {
        CostsSpec {
            fixed: 0.0,
            time: 1.0,
            distance: 0.0,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StopSpec {
    location: Location,
    #[serde(default)]
    duration: u32,
    window: Option<[u32; 2]>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceSpec {
    id: String,
    location: Location,
    #[serde(default)]
    duration: u32,
    window: Option<[u32; 2]>,
    #[serde(default)]
    delivery: Vec<i32>,
    #[serde(default)]
    pickup: Vec<i32>,
    #[serde(default)]
    skills: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ShipmentSpec {
    id: String,
    pickup: StopSpec,
    delivery: StopSpec,
    #[serde(default)]
    amount: Vec<i32>,
    #[serde(default)]
    skills: Vec<String>,
}

/// A tour to start from: a vehicle's id, and its jobs' ids in order, a shipment's twice.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct GivenSpec {
    vehicle: String,
    jobs: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    vehicles: Vec<VehicleSpec>,
    #[serde(default)]
    jobs: Vec<ServiceSpec>,
    #[serde(default)]
    shipments: Vec<ShipmentSpec>,
    #[serde(default)]
    initial: Vec<GivenSpec>,
    iterations: Option<u32>,
    idle: Option<u32>,
    #[serde(default)]
    seed: u64,
}

/// A problem as it was asked, before the travel between its places is known.
#[derive(Debug)]
pub struct Request {
    spec: Spec,
    /// The distinct locations, in the order they are first named.
    locations: Vec<Location>,
    /// The skills named, in the order they are first named: a skill's bit is its index.
    skills: Vec<String>,
    /// How many quantities the request counts.
    dimensions: usize,
}

impl Request {
    pub fn parse(json: &str) -> Result<Self, RequestError> {
        let spec: Spec = serde_json::from_str(json)?;
        let mut request = Request {
            spec,
            locations: Vec::new(),
            skills: Vec::new(),
            dimensions: 0,
        };
        if request.vehicles() > MOST_VEHICLES {
            return Err(RequestError::Fleet);
        }
        let mut named: Vec<Location> = Vec::new();
        let mut skills: Vec<String> = Vec::new();
        let mut amounts: Vec<(&str, usize)> = Vec::new();
        for vehicle in &request.spec.vehicles {
            named.push(vehicle.start);
            named.extend(vehicle.end);
            skills.extend(vehicle.skills.iter().cloned());
            amounts.push((&vehicle.id, vehicle.capacity.as_ref().map_or(0, Vec::len)));
        }
        for job in &request.spec.jobs {
            named.push(job.location);
            skills.extend(job.skills.iter().cloned());
            amounts.push((&job.id, job.delivery.len().max(job.pickup.len())));
        }
        for shipment in &request.spec.shipments {
            named.push(shipment.pickup.location);
            named.push(shipment.delivery.location);
            skills.extend(shipment.skills.iter().cloned());
            amounts.push((&shipment.id, shipment.amount.len()));
        }
        for location in named {
            if !request.locations.iter().any(|known| same(*known, location)) {
                request.locations.push(location);
            }
        }
        for skill in skills {
            if !request.skills.contains(&skill) {
                request.skills.push(skill);
            }
        }
        if request.skills.len() > 64 {
            return Err(RequestError::Skills);
        }
        for (id, count) in amounts {
            if count > DIMENSIONS {
                return Err(RequestError::Dimensions(id.to_owned()));
            }
            request.dimensions = request.dimensions.max(count);
        }
        Ok(request)
    }

    /// The distinct locations the request names: the matrix's places, in its order.
    #[must_use]
    pub fn locations(&self) -> &[Location] {
        &self.locations
    }

    /// How many jobs the request asks for, services and shipments together.
    #[must_use]
    pub fn jobs(&self) -> usize {
        self.spec.jobs.len() + self.spec.shipments.len()
    }

    /// How many vehicles the request asks for, each counted as often as it says.
    fn vehicles(&self) -> usize {
        let counts = self.spec.vehicles.iter().map(|spec| spec.count);
        counts.fold(0, usize::saturating_add)
    }

    /// How long to search, as the request asks, within `iterations` at most.
    #[must_use]
    pub fn settings(&self, iterations: u32) -> Settings {
        Settings {
            iterations: self.spec.iterations.unwrap_or(iterations).min(iterations),
            idle: self.spec.idle,
            seed: self.spec.seed,
        }
    }

    fn place(&self, location: Location) -> usize {
        self.locations
            .iter()
            .position(|known| same(*known, location))
            .expect("every location was listed")
    }

    fn skills(&self, names: &[String]) -> Skills {
        Skills(names.iter().fold(0, |bits, name| {
            let index = self
                .skills
                .iter()
                .position(|known| known == name)
                .expect("every skill was listed");
            bits | 1 << index
        }))
    }

    /// The problem, with `matrix` the travel between [`locations`](Self::locations).
    pub fn problem(&self, matrix: Matrix) -> Result<Problem, RequestError> {
        if matrix.size() != self.locations.len() {
            return Err(RequestError::Matrix(matrix.size(), self.locations.len()));
        }
        let load = |id: &str, amounts: &[i32]| {
            Load::new(amounts).ok_or_else(|| RequestError::Dimensions(id.to_owned()))
        };
        let window = |window: Option<[u32; 2]>| {
            window.map_or(Window::ALWAYS, |[open, close]| Window { open, close })
        };
        let stop = |spec: &StopSpec| Stop {
            place: self.place(spec.location),
            duration: spec.duration,
            window: window(spec.window),
        };
        let mut jobs = Vec::with_capacity(self.jobs());
        for job in &self.spec.jobs {
            jobs.push(Job {
                task: Task::Service {
                    stop: Stop {
                        place: self.place(job.location),
                        duration: job.duration,
                        window: window(job.window),
                    },
                    delivery: load(&job.id, &job.delivery)?,
                    pickup: load(&job.id, &job.pickup)?,
                },
                skills: self.skills(&job.skills),
            });
        }
        for shipment in &self.spec.shipments {
            jobs.push(Job {
                task: Task::Shipment {
                    pickup: stop(&shipment.pickup),
                    delivery: stop(&shipment.delivery),
                    amount: load(&shipment.id, &shipment.amount)?,
                },
                skills: self.skills(&shipment.skills),
            });
        }
        let mut vehicles = Vec::new();
        for spec in &self.spec.vehicles {
            let start = self.place(spec.start);
            let vehicle = Vehicle {
                start,
                end: if spec.open {
                    None
                } else {
                    Some(spec.end.map_or(start, |end| self.place(end)))
                },
                shift: window(spec.shift),
                // A vehicle that states no capacity carries as much as a load can count.
                capacity: match spec.capacity.as_deref() {
                    Some(capacity) => load(&spec.id, capacity)?,
                    None => Load([i32::MAX; DIMENSIONS]),
                },
                skills: self.skills(&spec.skills),
                costs: Costs {
                    fixed: spec.costs.fixed,
                    per_second: spec.costs.time,
                    per_metre: spec.costs.distance,
                },
            };
            vehicles.extend(std::iter::repeat_n(vehicle, spec.count));
        }
        Ok(Problem::new(jobs, vehicles, matrix)?)
    }

    /// The tours the request starts from, as the problem numbers its vehicles and jobs.
    pub fn initial(&self) -> Result<Vec<Given>, RequestError> {
        self.spec
            .initial
            .iter()
            .map(|given| {
                let vehicle = (0..self.vehicles())
                    .find(|&vehicle| self.vehicle(vehicle) == given.vehicle)
                    .ok_or_else(|| RequestError::Unknown(format!("vehicle {}", given.vehicle)))?;
                let jobs = given
                    .jobs
                    .iter()
                    .map(|id| {
                        (0..self.jobs())
                            .find(|&job| self.job(job) == id)
                            .ok_or_else(|| RequestError::Unknown(format!("job {id}")))
                    })
                    .collect::<Result<_, _>>()?;
                Ok(Given { vehicle, jobs })
            })
            .collect()
    }

    /// The id of a job of the problem.
    fn job(&self, job: usize) -> &str {
        match self.spec.jobs.get(job) {
            Some(service) => &service.id,
            None => &self.spec.shipments[job - self.spec.jobs.len()].id,
        }
    }

    /// The id of a vehicle of the problem: the spec's, numbered from 1 where it asked for
    /// more than one.
    fn vehicle(&self, mut vehicle: usize) -> String {
        for spec in &self.spec.vehicles {
            if vehicle < spec.count {
                return if spec.count == 1 {
                    spec.id.clone()
                } else {
                    format!("{}-{}", spec.id, vehicle + 1)
                };
            }
            vehicle -= spec.count;
        }
        unreachable!("a vehicle of the problem")
    }

    /// A solution of [`problem`](Self::problem), as JSON: each tour with where it starts
    /// and ends, its times, its cost and its stops in order -- its distance too, where the
    /// matrix knows distances -- and the ids of the jobs left undone.
    #[must_use]
    pub fn answer(&self, problem: &Problem, solution: &Solution) -> Value {
        let location = |place: usize| json!(self.locations[place]);
        let tours: Vec<Value> = solution
            .itineraries
            .iter()
            .map(|itinerary| {
                let vehicle = &problem.vehicles()[itinerary.vehicle];
                let stops: Vec<Value> = itinerary
                    .visits
                    .iter()
                    .map(|visit| {
                        let mut stop = json!({
                            "job": self.job(visit.job),
                            "type": match visit.role {
                                Role::Service => "service",
                                Role::Pickup => "pickup",
                                Role::Delivery => "delivery",
                            },
                            "location": location(visit.place),
                            "arrival": visit.arrival,
                            "start": visit.start,
                            "departure": visit.departure,
                        });
                        if self.dimensions > 0 {
                            stop["load"] = json!(visit.load.0[..self.dimensions]);
                        }
                        stop
                    })
                    .collect();
                let mut tour = json!({
                    "vehicle": self.vehicle(itinerary.vehicle),
                    "start": location(vehicle.start),
                    "end": vehicle.end.map(location),
                    "departure": itinerary.departure,
                    "arrival": itinerary.arrival,
                    "travel": itinerary.travel,
                    "cost": itinerary.cost,
                    "stops": stops,
                });
                // A matrix of times alone knows no distance, which is not one of zero.
                if problem.matrix().knows_distances() {
                    tour["distance"] = json!(itinerary.distance);
                }
                tour
            })
            .collect();
        let unassigned: Vec<&str> = solution
            .unassigned
            .iter()
            .map(|&job| self.job(job))
            .collect();
        json!({
            "cost": solution.cost,
            "travel": solution.itineraries.iter().map(|itinerary| u64::from(itinerary.travel)).sum::<u64>(),
            "iterations": solution.iterations,
            "tours": tours,
            "unassigned": unassigned,
        })
    }
}

/// Whether two locations are one place: the same numbers, to the bit.
fn same(a: Location, b: Location) -> bool {
    a[0].to_bits() == b[0].to_bits() && a[1].to_bits() == b[1].to_bits()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solve::solve;

    #[test]
    fn a_request_lists_each_location_once_and_answers_by_id() {
        let request = Request::parse(
            r#"{ "vehicles": [{ "id": "van", "start": [0, 0], "capacity": [2], "count": 2 }],
                 "jobs": [{ "id": "a", "location": [1, 0], "delivery": [2] },
                          { "id": "b", "location": [0, 0], "delivery": [2] }],
                 "shipments": [{ "id": "s", "amount": [1],
                                 "pickup": { "location": [1, 0] },
                                 "delivery": { "location": [2, 0] } }] }"#,
        )
        .unwrap();
        assert_eq!(request.locations(), [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]]);
        let times = (0..3).flat_map(|a: u32| (0..3).map(move |b: u32| Some(a.abs_diff(b) * 60)));
        let problem = request.problem(Matrix::new(3, times).unwrap()).unwrap();
        assert_eq!(problem.vehicles().len(), 2);
        let solution = solve(&problem, &Settings::default());
        let answer = request.answer(&problem, &solution);
        assert_eq!(answer["unassigned"], json!([]));
        assert_eq!(answer["tours"].as_array().unwrap().len(), 2);
        let ids: Vec<&str> = answer["tours"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tour| tour["vehicle"].as_str().unwrap())
            .collect();
        assert!(ids.iter().all(|id| *id == "van-1" || *id == "van-2"));
    }

    #[test]
    fn initial_tours_are_named_by_id_and_kept_without_iterations() {
        let text = |initial: &str| {
            format!(
                r#"{{ "vehicles": [{{ "id": "van", "start": [0, 0], "count": 2 }}],
                     "jobs": [{{ "id": "a", "location": [1, 0] }},
                              {{ "id": "b", "location": [2, 0] }}],
                     "initial": {initial}, "iterations": 0 }}"#
            )
        };
        let request =
            Request::parse(&text(r#"[{ "vehicle": "van-2", "jobs": ["b", "a"] }]"#)).unwrap();
        let initial = request.initial().unwrap();
        assert_eq!(
            initial,
            [Given {
                vehicle: 1,
                jobs: vec![1, 0]
            }]
        );
        let times = (0..3).flat_map(|a: u32| (0..3).map(move |b: u32| Some(a.abs_diff(b) * 60)));
        let problem = request.problem(Matrix::new(3, times).unwrap()).unwrap();
        let solution = crate::solve::solve_from(&problem, &request.settings(2000), &initial);
        let answer = request.answer(&problem, &solution);
        assert_eq!(answer["iterations"], 0);
        assert_eq!(answer["tours"][0]["vehicle"], "van-2");
        assert_eq!(answer["tours"][0]["stops"][0]["job"], "b");
        for unknown in [
            r#"[{ "vehicle": "truck", "jobs": [] }]"#,
            r#"[{ "vehicle": "van-1", "jobs": ["c"] }]"#,
        ] {
            assert!(matches!(
                Request::parse(&text(unknown)).unwrap().initial(),
                Err(RequestError::Unknown(_))
            ));
        }
    }

    #[test]
    fn a_request_with_a_field_it_does_not_know_is_refused() {
        assert!(matches!(
            Request::parse(r#"{ "vehicles": [], "job": [] }"#),
            Err(RequestError::Json(_))
        ));
    }

    #[test]
    fn a_fleet_too_large_to_keep_is_refused() {
        let fleet = |counts: [usize; 2]| {
            let [a, b] = counts;
            Request::parse(&format!(
                r#"{{ "vehicles": [{{ "id": "van", "start": [0, 0], "count": {a} }},
                                   {{ "id": "bike", "start": [0, 0], "count": {b} }}] }}"#
            ))
        };
        assert!(fleet([MOST_VEHICLES - 1, 1]).is_ok());
        for counts in [[MOST_VEHICLES, 1], [usize::MAX, 1]] {
            assert!(matches!(fleet(counts), Err(RequestError::Fleet)));
        }
    }
}
