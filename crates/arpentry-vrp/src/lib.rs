//! Vehicle routing: which vehicle does which job, in what order, at what time.
//!
//! A [`Problem`] states jobs -- services, a stop each, and shipments, carried from one stop
//! to another -- with their windows, durations, loads and skills, a fleet of vehicles with
//! their shifts, capacities, skills and costs, and a [`Matrix`] of the travel between the
//! places they name. [`solve()`] answers it with the cheapest [`Solution`] it finds by
//! ruin and recreate: take some jobs out of a solution, put them
//! back where they cost least, keep the result if it is good enough, and repeat.
//!
//! A travelling salesman is one vehicle that returns to its start; a capacitated problem,
//! vehicles with a capacity and jobs with a delivery; a problem with time windows, jobs with
//! windows and vehicles with shifts; pickup and delivery, shipments. They are one problem
//! here, and one search answers them all. That they are is what
//! [jsprit](https://github.com/graphhopper/jsprit) showed, and what this crate owes it.
//!
//! The modules, from the problem in to the solution out:
//!
//! - [`problem`] is what is asked, validated once;
//! - `tour` is a vehicle's tour, with the states that make weighing an insertion a look at
//!   its two neighbours;
//! - `plan`, a solution under search, and the context worked out from the problem once;
//! - `ruin` and `recreate`, the two halves of an iteration;
//! - [`solve`](mod@solve), the search;
//! - [`json`], a problem as JSON with its places named by location, and its solution;
//! - `roads`, behind the `routing` feature, the same with the times between the locations
//!   answered by a routing archive of `arpentry-routing`.
//!
//! The search is single-threaded, reads no clock and draws from a generator seeded by the
//! caller, so it builds for `wasm32-unknown-unknown` and gives the same answer anywhere.
//! It stops after a number of iterations, or when an observer says so: a Worker's clock does
//! not move while it computes, so a budget of time would be one it never spends.

pub mod json;
mod plan;
pub mod problem;
mod random;
mod recreate;
#[cfg(feature = "routing")]
pub mod roads;
mod ruin;
pub mod solve;
mod tour;

pub use json::{Request, RequestError};
pub use problem::{
    Costs, Job, Load, Matrix, Problem, ProblemError, Skills, Stop, Task, Vehicle, Window,
};
pub use solve::{
    Given, Itinerary, Progress, Settings, Solution, Visit, solve, solve_from, solve_with,
};
pub use tour::Role;
