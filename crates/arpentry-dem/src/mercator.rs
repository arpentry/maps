//! The Web Mercator projection (EPSG:3857) that map tiles are drawn in.
//!
//! Positions are in metres on a sphere of radius 6 378 137 m, which is what the
//! projection defines rather than an approximation of it. Tiles follow the XYZ scheme: `y` grows
//! southwards, and tile `(0, 0)` at zoom 0 covers the world.

use geo::{Coord, Rect};

/// The radius of the sphere Web Mercator projects onto, in metres.
const EARTH_RADIUS: f64 = 6_378_137.0;

/// Half the width of the projected world, in metres.
const HALF_WORLD: f64 = std::f64::consts::PI * EARTH_RADIUS;

/// Projects a longitude and a latitude, in degrees, to metres.
#[must_use]
pub fn project(lon: f64, lat: f64) -> Coord<f64> {
    let x = lon.to_radians() * EARTH_RADIUS;
    // asinh(tan φ) is ln(tan(π/4 + φ/2)) in a form that is exact at the equator.
    let y = lat.to_radians().tan().asinh() * EARTH_RADIUS;
    Coord { x, y }
}

/// Unprojects metres to a longitude and a latitude, in degrees.
#[must_use]
pub fn unproject(position: Coord<f64>) -> (f64, f64) {
    let lon = (position.x / EARTH_RADIUS).to_degrees();
    let lat =
        (2.0 * (position.y / EARTH_RADIUS).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees();
    (lon, lat)
}

/// How much ground one metre of the projection covers at a northing `y`, in metres: the
/// cosine of the latitude there.
///
/// Mercator stretches the world by the same factor in every direction at a point, more the
/// nearer it is to a pole, so a distance measured on the projection is this much shorter
/// on the ground. A slope measured over the projection's metres is flattened by the same
/// factor: at sixty degrees north, to half the ground's.
#[must_use]
pub fn ground_scale(y: f64) -> f64 {
    // The cosine of the latitude, written in the northing directly: φ = gd(y / R), and
    // cos(gd(t)) = 1 / cosh(t).
    1.0 / (y / EARTH_RADIUS).cosh()
}

/// The extent of a tile, in metres.
///
/// The tile need not exist: `x` beyond the row wraps around the world, and a `y` beyond the
/// column reaches past the pole, which is what a grid read with a border around a tile on
/// the edge of the world asks for.
#[must_use]
pub fn tile_bounds(zoom: u8, x: u32, y: u32) -> Rect<f64> {
    let side = 2.0 * HALF_WORLD / 2f64.powi(i32::from(zoom));
    let min_x = -HALF_WORLD + f64::from(x) * side;
    let max_y = HALF_WORLD - f64::from(y) * side;
    Rect::new(
        Coord {
            x: min_x,
            y: max_y - side,
        },
        Coord {
            x: min_x + side,
            y: max_y,
        },
    )
}

/// Widens a rectangle by a fraction of its width and height on every side.
///
/// A contour that leaves a tile has to arrive at the same place in the adjacent tile, so
/// the grid it is traced from covers a border around the tile and the contours are
/// translated back afterwards. A tile of 256 samples traced with a border of 16 is
/// `expand(tile_bounds(z, x, y), 16.0 / 256.0)`, sampled 288 on a side.
#[must_use]
pub fn expand(bounds: Rect<f64>, fraction: f64) -> Rect<f64> {
    let (dx, dy) = (bounds.width() * fraction, bounds.height() * fraction);
    Rect::new(
        Coord {
            x: bounds.min().x - dx,
            y: bounds.min().y - dy,
        },
        Coord {
            x: bounds.max().x + dx,
            y: bounds.max().y + dy,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_the_origin_and_the_edges() {
        assert_eq!(project(0.0, 0.0), Coord { x: 0.0, y: 0.0 });
        let corner = project(180.0, 85.051_128_779_806_6);
        assert!((corner.x - HALF_WORLD).abs() < 1e-6);
        assert!((corner.y - HALF_WORLD).abs() < 1e-3);
    }

    #[test]
    fn unproject_inverts_project() {
        for (lon, lat) in [(6.6327, 46.5218), (-122.4, 37.8), (151.2, -33.9)] {
            let (lon2, lat2) = unproject(project(lon, lat));
            assert!((lon - lon2).abs() < 1e-9 && (lat - lat2).abs() < 1e-9);
        }
    }

    #[test]
    fn ground_scale_is_the_cosine_of_the_latitude() {
        for lat in [0.0, 30.0, 46.5, 60.0, -75.0] {
            let scale = ground_scale(project(0.0, lat).y);
            assert!(
                (scale - f64::cos(f64::to_radians(lat))).abs() < 1e-12,
                "{lat}"
            );
        }
    }

    #[test]
    fn zoom_zero_is_the_world() {
        let world = tile_bounds(0, 0, 0);
        assert!((world.width() - 2.0 * HALF_WORLD).abs() < 1e-6);
        assert!((world.min().x + HALF_WORLD).abs() < 1e-6);
        assert!((world.max().y - HALF_WORLD).abs() < 1e-6);
    }

    #[test]
    fn expand_adds_a_border_on_every_side() {
        let tile = tile_bounds(3, 4, 2);
        let padded = expand(tile, 0.25);
        assert!((padded.width() - 1.5 * tile.width()).abs() < 1e-6);
        assert!((padded.min().x - (tile.min().x - tile.width() / 4.0)).abs() < 1e-6);
        assert!((padded.max().y - (tile.max().y + tile.height() / 4.0)).abs() < 1e-6);
    }

    #[test]
    fn tiles_grow_southwards() {
        let top = tile_bounds(1, 0, 0);
        let bottom = tile_bounds(1, 0, 1);
        assert!((top.min().y - bottom.max().y).abs() < 1e-6);
        assert!((top.min().y).abs() < 1e-6);
        assert!((bottom.min().y + HALF_WORLD).abs() < 1e-6);
    }
}
