//! Points on the Earth, as the graph stores them.

/// A point in tenths of a microdegree, longitude then latitude: a centimetre at the equator,
/// and eight bytes, which is what `GraphHopper` stores too.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Point {
    pub lon: i32,
    pub lat: i32,
}

const SCALE: f64 = 1e7;
const EARTH_RADIUS: f64 = 6_371_008.8;
/// The length of a degree of latitude, and of longitude at the equator, in metres.
pub const METRES_PER_DEGREE: f64 = EARTH_RADIUS * std::f64::consts::PI / 180.0;

impl Point {
    /// The point nearest a longitude and latitude in degrees.
    #[must_use]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "degrees within ±180 scale to within i32"
    )]
    pub fn from_degrees(lon: f64, lat: f64) -> Self {
        Point {
            lon: (lon * SCALE).round() as i32,
            lat: (lat * SCALE).round() as i32,
        }
    }

    #[must_use]
    pub fn lon(self) -> f64 {
        f64::from(self.lon) / SCALE
    }

    #[must_use]
    pub fn lat(self) -> f64 {
        f64::from(self.lat) / SCALE
    }

    /// The great-circle distance to another point, in metres.
    #[must_use]
    pub fn distance(self, other: Point) -> f64 {
        let (lat1, lat2) = (self.lat().to_radians(), other.lat().to_radians());
        let dlat = lat2 - lat1;
        let dlon = (other.lon() - self.lon()).to_radians();
        let a = (dlat / 2.0).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon / 2.0).sin().powi(2);
        2.0 * EARTH_RADIUS * a.sqrt().asin()
    }
}

/// Where a point falls on a line: the segment, the fraction along it, and how far off the
/// line the point is, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    pub segment: usize,
    pub along: f64,
    pub distance: f64,
}

/// The point of a line nearest `point`, measured on a plane tangent at `point`: exact enough
/// over the metres a click lands from a road.
#[must_use]
pub fn project(point: Point, line: &[Point]) -> Option<Projection> {
    let scale = point.lat().to_radians().cos();
    let local = |p: Point| {
        (
            (p.lon() - point.lon()) * scale * METRES_PER_DEGREE,
            (p.lat() - point.lat()) * METRES_PER_DEGREE,
        )
    };
    let mut best: Option<Projection> = None;
    for (segment, pair) in line.windows(2).enumerate() {
        let (ax, ay) = local(pair[0]);
        let (bx, by) = local(pair[1]);
        let (dx, dy) = (bx - ax, by - ay);
        let length = dx * dx + dy * dy;
        let along = if length > 0.0 {
            ((-ax * dx - ay * dy) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (px, py) = (ax + along * dx, ay + along * dy);
        let distance = (px * px + py * py).sqrt();
        if best.is_none_or(|best| distance < best.distance) {
            best = Some(Projection {
                segment,
                along,
                distance,
            });
        }
    }
    best
}

/// The point a fraction of the way from `a` to `b`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "between two i32 values, so within i32"
)]
pub fn between(a: Point, b: Point, along: f64) -> Point {
    let mix =
        |a: i32, b: i32| (f64::from(a) + (f64::from(b) - f64::from(a)) * along).round() as i32;
    Point {
        lon: mix(a.lon, b.lon),
        lat: mix(a.lat, b.lat),
    }
}

/// The length of a line in metres.
#[must_use]
pub fn length(line: &[Point]) -> f64 {
    line.windows(2).map(|pair| pair[0].distance(pair[1])).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_degree_of_latitude_is_about_111_km() {
        let a = Point::from_degrees(7.0, 46.0);
        let b = Point::from_degrees(7.0, 47.0);
        assert!((a.distance(b) - 111_195.0).abs() < 10.0);
    }

    #[test]
    fn a_point_projects_onto_the_nearest_segment() {
        let line = [
            Point::from_degrees(7.0, 46.0),
            Point::from_degrees(7.001, 46.0),
            Point::from_degrees(7.001, 46.001),
        ];
        let projection = project(Point::from_degrees(7.0015, 46.0005), &line).unwrap();
        assert_eq!(projection.segment, 1);
        assert!((projection.along - 0.5).abs() < 1e-6);
    }
}
