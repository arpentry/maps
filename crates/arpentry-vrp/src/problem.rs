//! What is asked: the jobs to do, the vehicles that may do them, and what it takes to travel
//! between the places they name.
//!
//! A [`Problem`] is validated once, by [`Problem::new`]: every place it names is in its
//! matrix and every window opens before it closes. Past that, the solver has no failure to
//! handle but the ones the problem itself holds -- a job no vehicle can reach in time is
//! left unassigned, which is an answer, not an error.

use std::ops::{Add, Sub};

/// How many quantities a load counts at most: weight, volume, pallets, seats.
///
/// Fixed so that a load is a value the solver copies freely, a few times per insertion it
/// weighs. A problem that counts fewer leaves the rest at zero.
pub const DIMENSIONS: usize = 4;

/// An amount in each of the dimensions a capacity is counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Load(pub [i32; DIMENSIONS]);

impl Load {
    pub const ZERO: Load = Load([0; DIMENSIONS]);

    /// The load of the first quantities given, the others zero; `None` for more than
    /// [`DIMENSIONS`].
    #[must_use]
    pub fn new(amounts: &[i32]) -> Option<Self> {
        let mut load = [0; DIMENSIONS];
        load.get_mut(..amounts.len())?.copy_from_slice(amounts);
        Some(Load(load))
    }

    /// Whether this load fits within `capacity` in every dimension.
    #[must_use]
    pub fn fits(self, capacity: Load) -> bool {
        self.0
            .iter()
            .zip(capacity.0)
            .all(|(&amount, room)| amount <= room)
    }

    /// The larger amount in each dimension.
    #[must_use]
    pub fn max(self, other: Load) -> Load {
        Load(std::array::from_fn(|i| self.0[i].max(other.0[i])))
    }
}

impl Add for Load {
    type Output = Load;
    fn add(self, other: Load) -> Load {
        Load(std::array::from_fn(|i| self.0[i] + other.0[i]))
    }
}

impl Sub for Load {
    type Output = Load;
    fn sub(self, other: Load) -> Load {
        Load(std::array::from_fn(|i| self.0[i] - other.0[i]))
    }
}

/// When something may happen: from `open` to `close`, in seconds from whatever origin the
/// problem counts from -- midnight, or the moment it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Window {
    pub open: u32,
    pub close: u32,
}

impl Window {
    /// Any time at all.
    pub const ALWAYS: Window = Window {
        open: 0,
        close: u32::MAX,
    };
}

impl Default for Window {
    fn default() -> Self {
        Window::ALWAYS
    }
}

/// The skills a vehicle has or a job needs, as a set of at most 64, numbered by whoever
/// states the problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Skills(pub u64);

impl Skills {
    /// Whether these skills include every one of `needed`.
    #[must_use]
    pub fn cover(self, needed: Skills) -> bool {
        needed.0 & !self.0 == 0
    }
}

/// Somewhere a vehicle stops for a job: the place, how long it stays, and when it may start.
///
/// The window bounds the start of the work, not its end: a stop that starts at its close
/// is on time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    /// An index into the problem's [`Matrix`].
    pub place: usize,
    /// Seconds.
    pub duration: u32,
    pub window: Window,
}

/// What a job asks of the vehicle that does it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Task {
    /// One stop. What is delivered there was loaded at the vehicle's start; what is picked
    /// up there is carried to its end. Either may be zero: a visit carries nothing.
    Service {
        stop: Stop,
        delivery: Load,
        pickup: Load,
    },
    /// Carried from one stop to another, by one vehicle, picked up before it is delivered.
    Shipment {
        pickup: Stop,
        delivery: Stop,
        amount: Load,
    },
}

/// Something to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub task: Task,
    /// What a vehicle must be able to do to take it.
    pub skills: Skills,
}

/// What a vehicle costs: once if it leaves at all, and for every second it drives and every
/// metre it covers. The solver minimises the sum over the fleet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Costs {
    pub fixed: f64,
    pub per_second: f64,
    pub per_metre: f64,
}

impl Default for Costs {
    /// Time alone, a second for a second: the fastest tours.
    fn default() -> Self {
        Costs {
            fixed: 0.0,
            per_second: 1.0,
            per_metre: 0.0,
        }
    }
}

/// A vehicle, and the one tour it may drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Vehicle {
    /// Where its tour starts.
    pub start: usize,
    /// Where it ends, or `None` for wherever its last job is.
    pub end: Option<usize>,
    /// When it may leave its start, and by when it must reach its end.
    pub shift: Window,
    /// The most it carries at once. No load is counted past an `i32`, so `i32::MAX` is as
    /// near as a vehicle comes to carrying anything.
    pub capacity: Load,
    pub skills: Skills,
    pub costs: Costs,
}

/// What travelling between two places takes: seconds, and metres where known.
///
/// Not necessarily symmetric -- a road network's is not. A pair with no way between them
/// is a value: a tour that would need it is not considered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    size: usize,
    times: Vec<u32>,
    distances: Option<Vec<u32>>,
}

/// Where a matrix has no way between two places.
const NONE: u32 = u32::MAX;

impl Matrix {
    /// A matrix of `size` places from its times row by row, `None` where there is no way;
    /// `None` itself where there are not `size × size` of them.
    #[must_use]
    pub fn new(size: usize, times: impl IntoIterator<Item = Option<u32>>) -> Option<Self> {
        let times: Vec<u32> = times
            .into_iter()
            .map(|time| time.map_or(NONE, |time| time.min(NONE - 1)))
            .collect();
        (times.len() == size.checked_mul(size)?).then_some(Matrix {
            size,
            times,
            distances: None,
        })
    }

    /// A matrix of `size` places, `time` answering the seconds from one to another, `None`
    /// where there is no way.
    pub fn from_fn(size: usize, mut time: impl FnMut(usize, usize) -> Option<u32>) -> Self {
        let mut times = Vec::with_capacity(size * size);
        for from in 0..size {
            for to in 0..size {
                times.push(time(from, to).map_or(NONE, |time| time.min(NONE - 1)));
            }
        }
        Matrix {
            size,
            times,
            distances: None,
        }
    }

    /// The same, with the metres of each way too, in the same order; `None` where there are
    /// not as many as there are times.
    #[must_use]
    pub fn with_distances(mut self, distances: impl IntoIterator<Item = u32>) -> Option<Self> {
        let distances: Vec<u32> = distances.into_iter().collect();
        (distances.len() == self.times.len()).then(|| {
            self.distances = Some(distances);
            self
        })
    }

    /// How many places it covers.
    #[must_use]
    pub fn size(&self) -> usize {
        self.size
    }

    /// Seconds from one place to another, or `None` where there is no way.
    #[must_use]
    pub fn time(&self, from: usize, to: usize) -> Option<u32> {
        let time = self.times[from * self.size + to];
        (time != NONE).then_some(time)
    }

    /// Whether the matrix knows the metres of its ways, or its times alone.
    #[must_use]
    pub fn knows_distances(&self) -> bool {
        self.distances.is_some()
    }

    /// Metres from one place to another, zero where the matrix does not know them.
    #[must_use]
    pub fn distance(&self, from: usize, to: usize) -> u32 {
        self.distances
            .as_ref()
            .map_or(0, |distances| distances[from * self.size + to])
    }
}

/// What can be wrong with a problem as it is stated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProblemError {
    #[error("job {job} stops at place {place}, beyond the matrix's {size}")]
    JobPlace {
        job: usize,
        place: usize,
        size: usize,
    },
    #[error("vehicle {vehicle} starts or ends at place {place}, beyond the matrix's {size}")]
    VehiclePlace {
        vehicle: usize,
        place: usize,
        size: usize,
    },
    #[error("job {0} has a window that closes before it opens")]
    JobWindow(usize),
    #[error("vehicle {0} has a shift that ends before it starts")]
    Shift(usize),
    #[error("job {0} asks for a negative amount")]
    Negative(usize),
}

/// A problem: the jobs, the vehicles, and the matrix of the places they name.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    jobs: Vec<Job>,
    vehicles: Vec<Vehicle>,
    matrix: Matrix,
}

impl Problem {
    /// The problem, once every place it names is in the matrix, every window opens before
    /// it closes and every amount is positive.
    pub fn new(
        jobs: Vec<Job>,
        vehicles: Vec<Vehicle>,
        matrix: Matrix,
    ) -> Result<Self, ProblemError> {
        let size = matrix.size();
        for (index, job) in jobs.iter().enumerate() {
            let (stops, amounts): (Vec<&Stop>, Vec<Load>) = match &job.task {
                Task::Service {
                    stop,
                    delivery,
                    pickup,
                } => (vec![stop], vec![*delivery, *pickup]),
                Task::Shipment {
                    pickup,
                    delivery,
                    amount,
                } => (vec![pickup, delivery], vec![*amount]),
            };
            for stop in stops {
                if stop.place >= size {
                    return Err(ProblemError::JobPlace {
                        job: index,
                        place: stop.place,
                        size,
                    });
                }
                if stop.window.open > stop.window.close {
                    return Err(ProblemError::JobWindow(index));
                }
            }
            if !amounts.iter().all(|amount| Load::ZERO.fits(*amount)) {
                return Err(ProblemError::Negative(index));
            }
        }
        for (index, vehicle) in vehicles.iter().enumerate() {
            for place in std::iter::once(vehicle.start).chain(vehicle.end) {
                if place >= size {
                    return Err(ProblemError::VehiclePlace {
                        vehicle: index,
                        place,
                        size,
                    });
                }
            }
            if vehicle.shift.open > vehicle.shift.close {
                return Err(ProblemError::Shift(index));
            }
        }
        Ok(Problem {
            jobs,
            vehicles,
            matrix,
        })
    }

    #[must_use]
    pub fn jobs(&self) -> &[Job] {
        &self.jobs
    }

    #[must_use]
    pub fn vehicles(&self) -> &[Vehicle] {
        &self.vehicles
    }

    #[must_use]
    pub fn matrix(&self) -> &Matrix {
        &self.matrix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_load_fits_only_where_every_dimension_does() {
        let capacity = Load::new(&[10, 2]).unwrap();
        assert!(Load::new(&[10, 2]).unwrap().fits(capacity));
        assert!(!Load::new(&[3, 3]).unwrap().fits(capacity));
        assert!(Load::new(&[1; DIMENSIONS + 1]).is_none());
    }

    #[test]
    fn a_matrix_answers_none_where_there_is_no_way() {
        let matrix = Matrix::new(2, [Some(0), None, Some(7), Some(0)]).unwrap();
        assert_eq!(matrix.time(0, 1), None);
        assert_eq!(matrix.time(1, 0), Some(7));
        assert_eq!(matrix.distance(1, 0), 0);
        assert!(Matrix::new(2, [Some(0)]).is_none());
    }

    #[test]
    fn a_problem_naming_a_place_beyond_its_matrix_is_refused() {
        let matrix = Matrix::new(1, [Some(0)]).unwrap();
        let vehicle = Vehicle {
            start: 0,
            end: Some(1),
            shift: Window::ALWAYS,
            capacity: Load::ZERO,
            skills: Skills::default(),
            costs: Costs::default(),
        };
        assert!(matches!(
            Problem::new(Vec::new(), vec![vehicle], matrix),
            Err(ProblemError::VehiclePlace { place: 1, .. })
        ));
    }
}
