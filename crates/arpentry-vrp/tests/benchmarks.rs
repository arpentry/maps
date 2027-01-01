//! Problems of the sizes the literature measures solvers on, against plans known to be good.
//!
//! They are made here, from a seed, after the classic benchmarks of Solomon (time windows),
//! of Christofides, Mingozzi and Toth (capacity) and of Li and Lim (pickup and delivery with
//! time windows), none of whose data is here. Two are planted: the tours are drawn first, and
//! the windows put around the times their stops are reached, so a good plan is known without
//! a solver. Distances are Euclidean, and a vehicle drives a unit of distance in a unit of
//! time; the matrix holds both in thousandths, rounded, and the cost reported is recomputed
//! from the coordinates.
//!
//! Slow in a debug build, so ignored by default:
//!
//! ```sh
//! cargo test --release -p arpentry-vrp --test benchmarks -- --ignored --nocapture
//! ```

mod common;

use std::time::Instant;

use arpentry_vrp::{
    Costs, Job, Load, Problem, Settings, Skills, Solution, Stop, Task, Vehicle, Window, solve,
};
use common::{check, plane, scatter};

const SCALE: f64 = 1000.0;
/// How long a stop of a planted tour lasts.
const SERVICE: f64 = 90.0;
/// How long before and after its planted time a stop may start.
const SLACK: f64 = 30.0;
const TOURS: usize = 10;
const STOPS: usize = 10;

fn scaled(value: f64) -> u32 {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let scaled = (value * SCALE).round() as u32;
    scaled
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// An instance: its problem, the coordinates of its places, and the length of a good plan.
struct Instance {
    problem: Problem,
    points: Vec<[f64; 2]>,
    known: f64,
}

/// `count` vehicles of a capacity at place 0, the depot.
fn depot(count: usize, capacity: i32) -> Vec<Vehicle> {
    (0..count)
        .map(|_| Vehicle {
            start: 0,
            end: Some(0),
            shift: Window::ALWAYS,
            capacity: Load::new(&[capacity]).unwrap(),
            skills: Skills::default(),
            costs: Costs::default(),
        })
        .collect()
}

/// Puts `stops` in the order of the shortest tour from `depot` through them all and back, by
/// trying each set of them with each last stop.
fn shortest(depot: [f64; 2], stops: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let (count, all) = (stops.len(), (1 << stops.len()) - 1);
    // For a set of stops and the last of them: the length so far, and the stop before.
    let mut best = vec![(f64::INFINITY, 0); (all + 1) * count];
    for last in 0..count {
        best[(1 << last) * count + last] = (distance(depot, stops[last]), last);
    }
    for set in 1..=all {
        for last in (0..count).filter(|last| set & (1 << last) != 0) {
            let (length, _) = best[set * count + last];
            for next in (0..count).filter(|next| set & (1 << next) == 0) {
                let longer = length + distance(stops[last], stops[next]);
                let entry = &mut best[(set | 1 << next) * count + next];
                if longer < entry.0 {
                    *entry = (longer, last);
                }
            }
        }
    }
    let home = |&last: &usize| best[all * count + last].0 + distance(stops[last], depot);
    let mut last = (0..count)
        .min_by(|a, b| home(a).total_cmp(&home(b)))
        .unwrap();
    let (mut set, mut order) = (all, Vec::new());
    while set != 0 {
        order.push(stops[last]);
        (set, last) = (set & !(1 << last), best[set * count + last].1);
    }
    order
}

/// A tour of [`STOPS`] stops in each of [`TOURS`] neighbourhoods around a depot, which
/// overlap: the places, the depot first and then tour after tour; when each is reached; and
/// the length of the tours.
fn planted(seed: u64) -> (Vec<[f64; 2]>, Vec<Window>, f64) {
    let depot = [500.0, 500.0];
    let mut points = vec![depot];
    let mut windows = vec![Window::ALWAYS];
    let mut length = 0.0;
    for (tour, stops) in scatter(TOURS * STOPS, seed).chunks(STOPS).enumerate() {
        #[expect(clippy::cast_precision_loss)]
        let angle = std::f64::consts::TAU * tour as f64 / TOURS as f64;
        let stops: Vec<[f64; 2]> = stops
            .iter()
            .map(|[x, y]| {
                [
                    depot[0] + 300.0 * angle.cos() + (x - 500.0) * 0.3,
                    depot[1] + 300.0 * angle.sin() + (y - 500.0) * 0.3,
                ]
            })
            .collect();
        // Every tour leaves late enough that no window opens before the day.
        let (mut place, mut time) = (depot, SLACK);
        for stop in shortest(depot, &stops) {
            length += distance(place, stop);
            time += distance(place, stop);
            windows.push(Window {
                open: scaled(time - SLACK),
                close: scaled(time + SLACK),
            });
            time += SERVICE;
            points.push(stop);
            place = stop;
        }
        length += distance(place, depot);
    }
    (points, windows, length)
}

/// A hundred deliveries, each within a window.
fn windows(seed: u64) -> Instance {
    let (points, windows, known) = planted(seed);
    let jobs = (1..points.len())
        .map(|place| Job {
            task: Task::Service {
                stop: Stop {
                    place,
                    duration: scaled(SERVICE),
                    window: windows[place],
                },
                delivery: Load::new(&[1]).unwrap(),
                pickup: Load::ZERO,
            },
            skills: Skills::default(),
        })
        .collect();
    #[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    let vehicles = depot(2 * TOURS, STOPS as i32);
    let problem = Problem::new(jobs, vehicles, plane(&points, SCALE)).unwrap();
    Instance {
        problem,
        points,
        known,
    }
}

/// Fifty shipments, each picked up and delivered within a window: in the planted tours, the
/// first half of a tour's stops load what the second half takes, in the same order.
fn shipments(seed: u64) -> Instance {
    let (points, windows, known) = planted(seed);
    let stop = |place: usize| Stop {
        place,
        duration: scaled(SERVICE),
        window: windows[place],
    };
    let jobs = (1..points.len())
        .filter(|place| (place - 1) % STOPS < STOPS / 2)
        .map(|place| Job {
            task: Task::Shipment {
                pickup: stop(place),
                delivery: stop(place + STOPS / 2),
                amount: Load::new(&[1]).unwrap(),
            },
            skills: Skills::default(),
        })
        .collect();
    #[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
    let vehicles = depot(2 * TOURS, STOPS as i32 / 2);
    let problem = Problem::new(jobs, vehicles, plane(&points, SCALE)).unwrap();
    Instance {
        problem,
        points,
        known,
    }
}

/// Fifty deliveries of 5 to 30 units anywhere on a square, by vehicles that carry 160.
fn capacity(seed: u64, known: f64) -> Instance {
    let mut points = scatter(51, seed);
    points[0] = [500.0, 500.0];
    let jobs = (1..points.len())
        .map(|place| Job {
            task: Task::Service {
                stop: Stop {
                    place,
                    duration: 0,
                    window: Window::ALWAYS,
                },
                #[expect(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                delivery: Load::new(&[5 + (place * 7 % 26) as i32]).unwrap(),
                pickup: Load::ZERO,
            },
            skills: Skills::default(),
        })
        .collect();
    let problem = Problem::new(jobs, depot(50, 160), plane(&points, SCALE)).unwrap();
    Instance {
        problem,
        points,
        known,
    }
}

/// The length of a solution's tours on the plane, unrounded.
fn length(instance: &Instance, solution: &Solution) -> f64 {
    solution
        .itineraries
        .iter()
        .map(|itinerary| {
            let mut places = vec![0];
            places.extend(itinerary.visits.iter().map(|visit| visit.place));
            places.push(0);
            places
                .windows(2)
                .map(|pair| distance(instance.points[pair[0]], instance.points[pair[1]]))
                .sum::<f64>()
        })
        .sum()
}

/// Solves an instance with the default iterations over seven seeds, and checks each solution
/// is within `tolerance` of the known length.
fn run(name: &str, instance: &Instance, tolerance: f64) {
    for seed in 0..7 {
        let started = Instant::now();
        let settings = Settings {
            seed,
            ..Settings::default()
        };
        let solution = solve(&instance.problem, &settings);
        let elapsed = started.elapsed();
        check(&instance.problem, &solution);
        let length = length(instance, &solution);
        let gap = (length - instance.known) / instance.known;
        println!(
            "{name:<9} {length:>9.2} against {:>9.2} ({:+.2}%), {} vehicles, {} undone, {:.2} s",
            instance.known,
            gap * 100.0,
            solution.itineraries.len(),
            solution.unassigned.len(),
            elapsed.as_secs_f64()
        );
        assert!(solution.unassigned.is_empty());
        assert!(
            gap < tolerance,
            "{name}: {length} is {:.1}% above {}",
            gap * 100.0,
            instance.known
        );
    }
}

#[test]
#[ignore = "slow in a debug build"]
fn a_hundred_deliveries_within_windows() {
    // Shorter than the planted tours, which their neighbours' windows leave room to improve:
    // the length every seed ends at.
    let instance = Instance {
        known: 10_987.37,
        ..windows(3)
    };
    run("windows", &instance, 0.001);
}

#[test]
#[ignore = "slow in a debug build"]
fn fifty_deliveries_within_a_capacity() {
    // The length every one of forty runs of 50,000 iterations ended at.
    run("capacity", &capacity(2, 8_378.70), 0.01);
}

#[test]
#[ignore = "slow in a debug build"]
fn fifty_shipments_within_windows() {
    run("shipments", &shipments(3), 0.001);
}
