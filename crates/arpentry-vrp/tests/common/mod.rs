//! What the tests share: a check of a solution that trusts nothing the solver computed,
//! and problems on a plane.

#![allow(dead_code, unreachable_pub, reason = "each test file uses part of it")]

use arpentry_vrp::{Load, Matrix, Problem, Role, Solution, Task};

/// Checks a solution against its problem from scratch: every job done once or left undone,
/// every shipment picked up before it is delivered by the same vehicle, every time
/// recomputed from the matrix and within its window, every load within the capacity, and
/// the cost the solver reports.
///
/// # Panics
///
/// With what is wrong, where anything is.
pub fn check(problem: &Problem, solution: &Solution) {
    let matrix = problem.matrix();
    let jobs = problem.jobs();
    let mut done = vec![0usize; jobs.len()];
    let mut total = 0.0;
    for itinerary in &solution.itineraries {
        let vehicle = &problem.vehicles()[itinerary.vehicle];
        let mut load = itinerary
            .visits
            .iter()
            .filter(|visit| visit.role == Role::Service)
            .fold(Load::ZERO, |load, visit| match &jobs[visit.job].task {
                Task::Service { delivery, .. } => load + *delivery,
                Task::Shipment { .. } => unreachable!(),
            });
        assert!(load.fits(vehicle.capacity), "loaded beyond the capacity");
        let (mut place, mut time) = (vehicle.start, itinerary.departure);
        assert!(time >= vehicle.shift.open, "leaves before its shift");
        let mut picked = Vec::new();
        let mut travel = 0u32;
        for visit in &itinerary.visits {
            let job = &jobs[visit.job];
            assert!(
                vehicle.skills.cover(job.skills),
                "a vehicle without the skills"
            );
            let (stop, more, less) = match (&job.task, visit.role) {
                (
                    Task::Service {
                        stop,
                        delivery,
                        pickup,
                    },
                    Role::Service,
                ) => (stop, *pickup, *delivery),
                (Task::Shipment { pickup, amount, .. }, Role::Pickup) => {
                    picked.push(visit.job);
                    (pickup, *amount, Load::ZERO)
                }
                (
                    Task::Shipment {
                        delivery, amount, ..
                    },
                    Role::Delivery,
                ) => {
                    assert!(picked.contains(&visit.job), "delivered before picked up");
                    (delivery, Load::ZERO, *amount)
                }
                _ => panic!("a visit of the wrong kind for its job"),
            };
            if visit.role != Role::Pickup {
                done[visit.job] += 1;
            }
            assert_eq!(stop.place, visit.place);
            let leg = matrix.time(place, stop.place).expect("a leg with a way");
            travel += leg;
            let arrival = time + leg;
            assert!(visit.arrival >= arrival, "arrives sooner than it can");
            let start = arrival.max(stop.window.open);
            assert_eq!(visit.start, start.max(visit.arrival));
            assert!(visit.start <= stop.window.close, "starts after its window");
            assert_eq!(visit.departure, visit.start + stop.duration);
            load = load + more - less;
            assert!(load.fits(vehicle.capacity), "carries beyond the capacity");
            assert_eq!(visit.load, load);
            (place, time) = (stop.place, visit.departure);
        }
        let end = match vehicle.end {
            Some(end) => {
                let leg = matrix.time(place, end).expect("a leg with a way");
                travel += leg;
                time + leg
            }
            None => time,
        };
        assert_eq!(itinerary.arrival, end);
        assert!(end <= vehicle.shift.close, "back after its shift");
        assert_eq!(itinerary.travel, travel);
        total += itinerary.cost;
    }
    for &job in &solution.unassigned {
        done[job] += 1;
    }
    assert!(
        done.iter().all(|&count| count == 1),
        "a job done twice or never"
    );
    if solution.unassigned.is_empty() {
        assert!(
            (total - solution.cost).abs() < 1e-6,
            "the cost is not the itineraries'"
        );
    } else {
        assert!(total < solution.cost, "a job left undone costs nothing");
    }
}

/// The matrix of points on a plane, a unit of distance a second, times `scale` and rounded.
pub fn plane(points: &[[f64; 2]], scale: f64) -> Matrix {
    let times = points.iter().flat_map(|a| {
        points.iter().map(move |b| {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let time = ((a[0] - b[0]).hypot(a[1] - b[1]) * scale).round() as u32;
            Some(time)
        })
    });
    Matrix::new(points.len(), times).unwrap()
}

/// Points scattered over a square of side 1000, from a seed.
pub fn scatter(count: usize, seed: u64) -> Vec<[f64; 2]> {
    let mut state = seed;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        #[expect(clippy::cast_precision_loss)]
        let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
        unit * 1000.0
    };
    (0..count).map(|_| [next(), next()]).collect()
}
