//! Web Mercator, the plane every coordinate of a collection lies in.
//!
//! Longitude and latitude appear only at the edges of the system -- where a file in degrees
//! is imported, and where a collection is written out as text -- so these two conversions
//! are the only place they are turned into metres and back.

use std::f64::consts::PI;

/// The width of the world in Web Mercator metres: the circumference of the sphere the
/// projection is defined on, at the equator.
pub const WORLD: f64 = 40_075_016.686;

/// The latitude at which Web Mercator makes the world square, and beyond which it has no
/// tiles. A latitude past it is clamped to it.
pub const MAX_LATITUDE: f64 = 85.051_128_779_806_59;

const RADIUS: f64 = WORLD / (2.0 * PI);

/// The position in metres of a longitude and a latitude in degrees.
#[must_use]
pub fn from_degrees(lon: f64, lat: f64) -> [f64; 2] {
    let lat = lat.clamp(-MAX_LATITUDE, MAX_LATITUDE);
    [
        RADIUS * lon.to_radians(),
        RADIUS * (PI / 4.0 + lat.to_radians() / 2.0).tan().ln(),
    ]
}

/// The longitude and the latitude in degrees of a position in metres.
#[must_use]
pub fn to_degrees(x: f64, y: f64) -> [f64; 2] {
    [
        (x / RADIUS).to_degrees(),
        (2.0 * (y / RADIUS).exp().atan() - PI / 2.0).to_degrees(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_world_is_square() {
        let [west, south] = from_degrees(-180.0, -MAX_LATITUDE);
        let [east, north] = from_degrees(180.0, MAX_LATITUDE);
        assert!((east - west - WORLD).abs() < 1e-6);
        assert!((north - south - WORLD).abs() < 1e-3);
    }

    #[test]
    fn converts_both_ways() {
        let [x, y] = from_degrees(6.6323, 46.5197);
        let [lon, lat] = to_degrees(x, y);
        assert!((lon - 6.6323).abs() < 1e-12 && (lat - 46.5197).abs() < 1e-12);
    }

    #[test]
    fn clamps_the_poles() {
        assert_eq!(from_degrees(0.0, 90.0), from_degrees(0.0, MAX_LATITUDE));
    }
}
