//! The solver on problems whose answers are known, or checkable from scratch.

mod common;

use arpentry_vrp::{
    Costs, Given, Job, Load, Matrix, Problem, Settings, Skills, Stop, Task, Vehicle, Window, solve,
    solve_from,
};
use common::{check, plane, scatter};

fn service(place: usize) -> Job {
    Job {
        task: Task::Service {
            stop: Stop {
                place,
                duration: 0,
                window: Window::ALWAYS,
            },
            delivery: Load::ZERO,
            pickup: Load::ZERO,
        },
        skills: Skills::default(),
    }
}

fn vehicle(start: usize) -> Vehicle {
    Vehicle {
        start,
        end: Some(start),
        shift: Window::ALWAYS,
        capacity: Load([i32::MAX; arpentry_vrp::problem::DIMENSIONS]),
        skills: Skills::default(),
        costs: Costs::default(),
    }
}

/// A travelling salesman from place 0 through every other place.
fn salesman(matrix: Matrix) -> Problem {
    let jobs = (1..matrix.size()).map(service).collect();
    Problem::new(jobs, vec![vehicle(0)], matrix).unwrap()
}

/// The shortest tour from place 0 through every other, by trying every order.
fn shortest(matrix: &Matrix) -> u32 {
    fn permute(order: &mut Vec<usize>, k: usize, matrix: &Matrix, best: &mut u32) {
        if k == order.len() {
            let mut length = 0;
            let mut at = 0;
            for &place in order.iter() {
                length += matrix.time(at, place).unwrap();
                at = place;
            }
            *best = (*best).min(length + matrix.time(at, 0).unwrap());
            return;
        }
        for i in k..order.len() {
            order.swap(k, i);
            permute(order, k + 1, matrix, best);
            order.swap(k, i);
        }
    }
    let mut order: Vec<usize> = (1..matrix.size()).collect();
    let mut best = u32::MAX;
    permute(&mut order, 0, matrix, &mut best);
    best
}

#[test]
fn a_small_salesman_finds_the_shortest_tour() {
    for seed in 0..10 {
        let matrix = plane(&scatter(9, seed), 1.0);
        let optimum = shortest(&matrix);
        let problem = salesman(matrix);
        let settings = Settings {
            iterations: 300,
            seed,
            ..Settings::default()
        };
        let solution = solve(&problem, &settings);
        check(&problem, &solution);
        assert!(solution.unassigned.is_empty());
        assert_eq!(solution.itineraries[0].travel, optimum, "seed {seed}");
    }
}

#[test]
fn a_salesman_on_a_circle_goes_round_it() {
    let count = 40;
    let points: Vec<[f64; 2]> = (0..count)
        .map(|i| {
            let angle = f64::from(i) * std::f64::consts::TAU / f64::from(count);
            [1000.0 * angle.cos(), 1000.0 * angle.sin()]
        })
        .collect();
    let matrix = plane(&points, 1.0);
    // Every side is the same rounded length, so going round is as short as it gets.
    let side = matrix.time(0, 1).unwrap();
    let problem = salesman(matrix);
    let solution = solve(&problem, &Settings::default());
    check(&problem, &solution);
    assert_eq!(solution.itineraries[0].travel, side * 40);
}

#[test]
fn the_same_seed_gives_the_same_solution() {
    let matrix = plane(&scatter(30, 1), 1.0);
    let problem = salesman(matrix);
    let settings = Settings {
        iterations: 200,
        seed: 42,
        ..Settings::default()
    };
    assert_eq!(solve(&problem, &settings), solve(&problem, &settings));
}

/// Deliveries from a depot in the middle, with windows, to vehicles of some capacity.
fn deliveries(count: usize, seed: u64, capacity: i32, windows: bool) -> Problem {
    let mut points = vec![[500.0, 500.0]];
    points.extend(scatter(count, seed));
    let matrix = plane(&points, 1.0);
    let jobs = (1..=count)
        .map(|place| {
            let open = u32::try_from(place * 37 % 2000).unwrap();
            Job {
                task: Task::Service {
                    stop: Stop {
                        place,
                        duration: 10,
                        window: if windows {
                            Window {
                                open,
                                close: open + 600,
                            }
                        } else {
                            Window::ALWAYS
                        },
                    },
                    delivery: Load::new(&[i32::try_from(1 + place % 5).unwrap()]).unwrap(),
                    pickup: Load::new(&[i32::try_from(place % 3).unwrap()]).unwrap(),
                },
                skills: Skills::default(),
            }
        })
        .collect();
    let vehicles = (0..count)
        .map(|_| Vehicle {
            capacity: Load::new(&[capacity]).unwrap(),
            shift: Window {
                open: 0,
                close: 5000,
            },
            ..vehicle(0)
        })
        .collect();
    Problem::new(jobs, vehicles, matrix).unwrap()
}

#[test]
fn deliveries_keep_every_capacity_and_window() {
    for (windows, seed) in [(false, 3), (true, 4)] {
        let problem = deliveries(60, seed, 20, windows);
        let solution = solve(
            &problem,
            &Settings {
                iterations: 500,
                ..Settings::default()
            },
        );
        check(&problem, &solution);
        assert!(solution.unassigned.is_empty(), "{:?}", solution.unassigned);
    }
}

/// Deliveries of one amount each from place 0, to vehicles of one capacity.
fn heavy(amounts: &[i32], vehicles: usize, capacity: i32) -> Problem {
    let mut points = vec![[500.0, 500.0]];
    points.extend(scatter(amounts.len(), 5));
    let jobs = amounts.iter().enumerate().map(|(at, &amount)| {
        let mut job = service(at + 1);
        if let Task::Service { delivery, .. } = &mut job.task {
            *delivery = Load::new(&[amount]).unwrap();
        }
        job
    });
    let vehicle = Vehicle {
        capacity: Load::new(&[capacity]).unwrap(),
        ..vehicle(0)
    };
    Problem::new(jobs.collect(), vec![vehicle; vehicles], plane(&points, 1.0)).unwrap()
}

#[test]
fn a_fleet_delivers_more_than_one_load_can_count() {
    // 2.5 thousand million in all, past an `i32`, and 250 million a vehicle.
    let problem = heavy(&[10_000_000; 250], 10, 250_000_000);
    let settings = Settings {
        iterations: 20,
        ..Settings::default()
    };
    let solution = solve(&problem, &settings);
    check(&problem, &solution);
    assert!(solution.unassigned.is_empty(), "{:?}", solution.unassigned);
}

#[test]
fn a_vehicle_that_carries_anything_carries_what_a_load_can_count() {
    let problem = heavy(&[1_500_000_000, 1_500_000_000], 1, i32::MAX);
    let settings = Settings {
        iterations: 20,
        ..Settings::default()
    };
    let solution = solve(&problem, &settings);
    check(&problem, &solution);
    assert_eq!(solution.unassigned.len(), 1);
    // Nor does a tour given with both of them hold more.
    let given = Given {
        vehicle: 0,
        jobs: vec![0, 1],
    };
    let solution = solve_from(&problem, &settings, &[given]);
    check(&problem, &solution);
    assert_eq!(solution.unassigned.len(), 1);
}

#[test]
fn shipments_are_carried_from_their_pickup_to_their_delivery() {
    let mut points = vec![[500.0, 500.0]];
    points.extend(scatter(40, 9));
    let matrix = plane(&points, 1.0);
    let jobs = (0..20)
        .map(|i| Job {
            task: Task::Shipment {
                pickup: Stop {
                    place: 1 + 2 * i,
                    duration: 5,
                    window: Window::ALWAYS,
                },
                delivery: Stop {
                    place: 2 + 2 * i,
                    duration: 5,
                    window: Window::ALWAYS,
                },
                amount: Load::new(&[1]).unwrap(),
            },
            skills: Skills::default(),
        })
        .collect();
    let vehicles = (0..3)
        .map(|_| Vehicle {
            capacity: Load::new(&[3]).unwrap(),
            ..vehicle(0)
        })
        .collect();
    let problem = Problem::new(jobs, vehicles, matrix).unwrap();
    let solution = solve(
        &problem,
        &Settings {
            iterations: 500,
            ..Settings::default()
        },
    );
    check(&problem, &solution);
    assert!(solution.unassigned.is_empty());
}

#[test]
fn a_job_no_vehicle_can_do_is_left_undone() {
    // Place 2 cannot be reached; job 2 is too heavy; job 3 needs a skill nobody has.
    let mut times = vec![
        Some(0),
        Some(5),
        None,
        Some(5),
        Some(0),
        None,
        None,
        None,
        Some(0),
    ];
    times.truncate(9);
    let matrix = Matrix::new(3, times).unwrap();
    let mut heavy = service(1);
    if let Task::Service { delivery, .. } = &mut heavy.task {
        *delivery = Load::new(&[11]).unwrap();
    }
    let mut skilled = service(1);
    skilled.skills = Skills(1);
    let jobs = vec![service(1), service(2), heavy, skilled];
    let vehicles = vec![Vehicle {
        capacity: Load::new(&[10]).unwrap(),
        ..vehicle(0)
    }];
    let problem = Problem::new(jobs, vehicles, matrix).unwrap();
    let solution = solve(&problem, &Settings::default());
    check(&problem, &solution);
    assert_eq!(solution.unassigned, [1, 2, 3]);
    assert_eq!(solution.itineraries[0].travel, 10);
}

#[test]
fn an_open_tour_ends_at_its_last_stop() {
    let points: Vec<[f64; 2]> = (0..6).map(|i| [f64::from(i) * 100.0, 0.0]).collect();
    let matrix = plane(&points, 1.0);
    let jobs = (1..6).map(service).collect();
    let vehicles = vec![Vehicle {
        end: None,
        ..vehicle(0)
    }];
    let problem = Problem::new(jobs, vehicles, matrix).unwrap();
    let solution = solve(&problem, &Settings::default());
    check(&problem, &solution);
    assert_eq!(solution.itineraries[0].travel, 500);
    assert_eq!(solution.itineraries[0].visits.last().unwrap().place, 5);
}

#[test]
fn a_fixed_cost_fills_fewer_vehicles() {
    let problem = deliveries(30, 5, 1000, false);
    let spread = solve(&problem, &Settings::default());
    let vehicles: Vec<Vehicle> = problem
        .vehicles()
        .iter()
        .map(|vehicle| Vehicle {
            costs: Costs {
                fixed: 100_000.0,
                ..vehicle.costs
            },
            ..vehicle.clone()
        })
        .collect();
    let problem =
        Problem::new(problem.jobs().to_vec(), vehicles, problem.matrix().clone()).unwrap();
    let packed = solve(&problem, &Settings::default());
    check(&problem, &packed);
    assert!(packed.itineraries.len() <= spread.itineraries.len());
    assert!(packed.unassigned.is_empty());
    // Within a shift of 5000, a car carrying everything still needs more than one tour.
    assert!(!packed.itineraries.is_empty());
}

/// Places on a line a hundred seconds apart, place 0 the depot, a job at each other.
fn line(places: usize, vehicles: usize, capacity: i32) -> Problem {
    let points: Vec<[f64; 2]> = (0..places)
        .map(|i| [f64::from(u32::try_from(i).unwrap()) * 100.0, 0.0])
        .collect();
    let jobs = (1..places)
        .map(|place| {
            let mut job = service(place);
            if let Task::Service { delivery, .. } = &mut job.task {
                *delivery = Load::new(&[1]).unwrap();
            }
            job
        })
        .collect();
    let vehicles = (0..vehicles)
        .map(|_| Vehicle {
            capacity: Load::new(&[capacity]).unwrap(),
            ..vehicle(0)
        })
        .collect();
    Problem::new(jobs, vehicles, plane(&points, 1.0)).unwrap()
}

fn order(solution: &arpentry_vrp::Solution, vehicle: usize) -> Vec<usize> {
    solution
        .itineraries
        .iter()
        .find(|itinerary| itinerary.vehicle == vehicle)
        .map(|itinerary| itinerary.visits.iter().map(|visit| visit.job).collect())
        .unwrap_or_default()
}

#[test]
fn given_tours_are_kept_as_given_without_iterations() {
    // A zigzag, far from the best order, timed as it is.
    let problem = line(6, 1, 10);
    let given = [arpentry_vrp::Given {
        vehicle: 0,
        jobs: vec![4, 0, 3, 1, 2],
    }];
    let settings = Settings {
        iterations: 0,
        ..Settings::default()
    };
    let solution = arpentry_vrp::solve_from(&problem, &settings, &given);
    check(&problem, &solution);
    assert_eq!(order(&solution, 0), [4, 0, 3, 1, 2]);
    assert_eq!(solution.iterations, 0);
    // With iterations, the search improves on it.
    let improved = arpentry_vrp::solve_from(&problem, &Settings::default(), &given);
    check(&problem, &improved);
    assert!(improved.cost < solution.cost);
    assert_eq!(improved.itineraries[0].travel, 1000);
}

#[test]
fn a_job_left_out_of_the_given_tours_is_inserted_without_reordering_them() {
    let problem = line(6, 2, 10);
    let given = [
        arpentry_vrp::Given {
            vehicle: 0,
            jobs: vec![3, 1],
        },
        arpentry_vrp::Given {
            vehicle: 1,
            jobs: vec![0],
        },
    ];
    let settings = Settings {
        iterations: 0,
        ..Settings::default()
    };
    let solution = arpentry_vrp::solve_from(&problem, &settings, &given);
    check(&problem, &solution);
    // Jobs 2 and 4 go where they cost least; the given order stays.
    let first = order(&solution, 0);
    let kept: Vec<usize> = first
        .iter()
        .copied()
        .filter(|job| [3, 1].contains(job))
        .collect();
    assert_eq!(kept, [3, 1]);
    assert!(order(&solution, 1).contains(&0));
    assert!(solution.unassigned.is_empty());
}

#[test]
fn a_given_job_that_would_break_the_capacity_goes_elsewhere() {
    let problem = line(5, 2, 2);
    let given = [arpentry_vrp::Given {
        vehicle: 0,
        jobs: vec![0, 1, 2],
    }];
    let settings = Settings {
        iterations: 0,
        ..Settings::default()
    };
    let solution = arpentry_vrp::solve_from(&problem, &settings, &given);
    check(&problem, &solution);
    assert_eq!(order(&solution, 0)[..2], [0, 1]);
    assert!(solution.unassigned.is_empty());
}

#[test]
fn a_vehicle_with_no_way_out_of_its_start_stays_there() {
    // Place 0 lies too far from any road, so it has no way anywhere, itself included.
    let matrix = Matrix::from_fn(3, |from, to| {
        (from != 0 && to != 0).then(|| u32::try_from(from.abs_diff(to)).unwrap())
    });
    let vehicles = vec![vehicle(0), vehicle(1)];
    let problem = Problem::new(vec![service(2)], vehicles, matrix.clone()).unwrap();
    let solution = solve(&problem, &Settings::default());
    check(&problem, &solution);
    assert!(solution.unassigned.is_empty());
    assert_eq!(solution.itineraries[0].vehicle, 1);

    let problem = Problem::new(vec![service(2)], vec![vehicle(0)], matrix).unwrap();
    let solution = solve(&problem, &Settings::default());
    check(&problem, &solution);
    assert_eq!(solution.unassigned, [0]);
}

#[test]
fn a_vehicle_costs_the_whole_way_to_its_end_once_it_is_sent() {
    // The job is next to the depot. The first vehicle ends its tour far away, which the
    // job hardly lengthens, but the second is back at once.
    let points = [[0.0, 0.0], [1.0, 0.0], [100.0, 0.0]];
    let vehicles = vec![
        Vehicle {
            end: Some(2),
            ..vehicle(0)
        },
        vehicle(0),
    ];
    let problem = Problem::new(vec![service(1)], vehicles, plane(&points, 1.0)).unwrap();
    let solution = solve(&problem, &Settings::default());
    check(&problem, &solution);
    assert_eq!(solution.itineraries[0].vehicle, 1);
    assert_eq!(solution.itineraries[0].travel, 2);
}

#[test]
fn a_matrix_with_ways_missing_and_detours_that_pay_is_solved_all_the_same() {
    // Times drawn at random keep to no triangle inequality: the way past a stop can be
    // slower than the way through it, or not be there.
    for seed in 0..40 {
        let draws = scatter(64, seed);
        let matrix = Matrix::from_fn(8, |from, to| {
            let [exists, time] = draws[from * 8 + to];
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let time = 1 + (time / 10.0) as u32;
            (exists < 700.0).then_some(time)
        });
        let jobs = (1..8)
            .map(|place| {
                let mut job = service(place);
                if let Task::Service { stop, .. } = &mut job.task {
                    stop.window.close = 40 + 20 * u32::try_from(place).unwrap();
                }
                job
            })
            .collect();
        let problem = Problem::new(jobs, vec![vehicle(0), vehicle(0)], matrix).unwrap();
        let settings = Settings {
            iterations: 200,
            seed,
            ..Settings::default()
        };
        check(&problem, &solve(&problem, &settings));
    }
}
