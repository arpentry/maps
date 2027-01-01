//! Tours over roads: a request's locations in degrees, the times between them answered by a
//! routing archive, and the solution.

use arpentry_io::AsyncReadAt;
use arpentry_routing::{Point, Reads, Router};
use serde_json::Value;

use crate::json::{Request, RequestError};
use crate::problem::Matrix;
use crate::solve::solve_from;

/// What can go wrong planning tours over roads.
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error(transparent)]
    Request(#[from] RequestError),
    #[error("cannot read the routing archive")]
    Routing(#[from] arpentry_routing::Error),
}

/// Tours planned over roads, and what finding them cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    /// The solution as [`Request::answer`] writes it.
    pub answer: Value,
    /// What the matrix read of the archive.
    pub reads: Reads,
    /// How many of the request's locations lie too far from a road to be reached.
    pub unsnapped: usize,
    /// How many iterations the search ran.
    pub iterations: u32,
}

/// Plans the tours `request` asks for, its locations longitude and latitude in degrees,
/// over the roads of `router`'s profile, from the tours it starts from if it names any,
/// searching `iterations` at most.
///
/// The router answers the times between every pair of locations ([`Router::matrix`]), in
/// milliseconds, which the search counts in seconds. A location too far from a road has no
/// time to or from any other, so its jobs are left undone and a vehicle that starts there
/// does nothing.
pub async fn plan<R: AsyncReadAt>(
    router: &Router<R>,
    request: &Request,
    iterations: u32,
) -> Result<Planned, PlanError> {
    // Checked before the archive is read: a tour naming what is not there is the request's
    // fault, and costs nothing to find.
    let initial = request.initial()?;
    let points: Vec<Point> = request
        .locations()
        .iter()
        .map(|&[lon, lat]| Point::from_degrees(lon, lat))
        .collect();
    let times = router.matrix(&points).await?;
    let matrix = Matrix::from_fn(times.size(), |from, to| {
        times.time(from, to).map(|ms| ms.saturating_add(500) / 1000)
    });
    let problem = request.problem(matrix)?;
    let solution = solve_from(&problem, &request.settings(iterations), &initial);
    Ok(Planned {
        answer: request.answer(&problem, &solution),
        reads: times.reads,
        unsnapped: times.snapped.iter().filter(|&&snapped| !snapped).count(),
        iterations: solution.iterations,
    })
}
