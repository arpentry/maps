//! Shading a grid as if lit by a distant light source.
//!
//! Ported from `HillshadeCalculator.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use crate::Grid;

/// Where the light shading a grid comes from, in degrees.
///
/// The default is the cartographic convention: 45 degrees up, from the north-west, which
/// keeps ridges reading as ridges rather than valleys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Light {
    /// The altitude of the light above the horizon: 0 is grazing, 90 is overhead.
    pub altitude: f64,
    /// The compass bearing the light shines from, clockwise from north: 315 is north-west.
    pub azimuth: f64,
}

impl Default for Light {
    fn default() -> Self {
        Light {
            altitude: 45.0,
            azimuth: 315.0,
        }
    }
}

/// Shades every sample of a grid for a light source, from 0 (in shadow) to 255 (fully lit).
///
/// The slope and the aspect of the surface at a sample are estimated from its eight
/// neighbours, weighting the four that share an edge with it twice as much as the four that
/// only share a corner, and the sample is lit by the cosine of the angle between its normal
/// and the light.
///
/// `spacing` is the ground distance between two neighbouring samples, in the unit of the
/// values, asked for by row: the same for every row of most grids, but a grid in Web
/// Mercator covers less ground per sample the nearer its row is to a pole, and a slope
/// measured over the projection's metres there is flatter than the ground's (see
/// [`mercator::ground_scale`](crate::mercator::ground_scale)). Halving it exaggerates the
/// relief, which is what a map does to make it read.
///
/// The border of the grid is repeated outwards, so the samples along it shade like their
/// neighbours rather than like a cliff. A sample that is not a number, or has one among its
/// neighbours, shades as not a number.
///
/// Inverting the result -- `shade.map(|s| 255.0 - s)` -- turns the shadows into the high
/// ground, so that their outline can be traced the same way as a contour.
#[must_use]
#[expect(
    clippy::similar_names,
    reason = "the partial derivatives carry their usual names"
)]
pub fn hillshade(grid: &Grid, spacing: impl Fn(usize) -> f64, light: Light) -> Grid {
    // Compass bearings run clockwise from north, whereas the aspect computed below runs
    // counterclockwise from east; the light is turned into the latter convention once,
    // rather than the aspect of every sample into the former.
    let azimuth = (360.0 - light.azimuth + 90.0).to_radians();
    let zenith = (90.0 - light.altitude).to_radians();
    let (sin_zenith, cos_zenith) = zenith.sin_cos();
    let (sin_azimuth, cos_azimuth) = azimuth.sin_cos();

    let (width, height) = (grid.width(), grid.height());
    Grid::from_fn(width, height, |x, y| {
        // The neighbours, with the border of the grid repeated outwards.
        let (west, east) = (x.saturating_sub(1), (x + 1).min(width - 1));
        let (north, south) = (y.saturating_sub(1), (y + 1).min(height - 1));
        let top_left = grid[(west, north)];
        let top = grid[(x, north)];
        let top_right = grid[(east, north)];
        let left = grid[(west, y)];
        let right = grid[(east, y)];
        let bottom_left = grid[(west, south)];
        let bottom = grid[(x, south)];
        let bottom_right = grid[(east, south)];

        let cell_size = spacing(y);
        let dzdx = ((top_right + 2.0 * right + bottom_right)
            - (top_left + 2.0 * left + bottom_left))
            / (8.0 * cell_size);
        let dzdy = ((bottom_left + 2.0 * bottom + bottom_right)
            - (top_left + 2.0 * top + top_right))
            / (8.0 * cell_size);

        // The textbook form is cos(zenith) cos(slope) + sin(zenith) sin(slope)
        // cos(azimuth - aspect), with slope = atan(g) for the gradient g and aspect =
        // atan2(dzdy, -dzdx). Every trigonometric term of the surface has a closed form in
        // the gradient -- cos(slope) is 1 / sqrt(1 + g^2), and sin(slope) cos(aspect) and
        // sin(slope) sin(aspect) are -dzdx and dzdy over the same root -- so the shade is
        // computed from the gradient directly, which is ten times cheaper than the six
        // transcendental calls and agrees with them to the last bits.
        let norm = (1.0 + dzdx * dzdx + dzdy * dzdy).sqrt();
        let lit = cos_zenith + sin_zenith * (dzdy * sin_azimuth - dzdx * cos_azimuth);
        (255.0 * lit / norm).clamp(0.0, 255.0)
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::similar_names)]

    use super::*;

    #[test]
    fn flat_ground_is_lit_by_the_altitude_alone() {
        let flat = Grid::new(4, 4);
        let shade = hillshade(
            &flat,
            |_| 1.0,
            Light {
                altitude: 90.0,
                azimuth: 315.0,
            },
        );
        assert!(shade.values().iter().all(|&s| (s - 255.0).abs() < 1e-9));
        let shade = hillshade(
            &flat,
            |_| 1.0,
            Light {
                altitude: 30.0,
                azimuth: 0.0,
            },
        );
        assert!(shade.values().iter().all(|&s| (s - 127.5).abs() < 1e-9));
    }

    #[test]
    fn slopes_facing_the_light_are_brighter() {
        // Rises towards the east, so the slope faces west.
        let ramp = Grid::from_fn(5, 5, |x, _| x as f64);
        let from_east = hillshade(
            &ramp,
            |_| 1.0,
            Light {
                altitude: 45.0,
                azimuth: 90.0,
            },
        )[(2, 2)];
        let from_west = hillshade(
            &ramp,
            |_| 1.0,
            Light {
                altitude: 45.0,
                azimuth: 270.0,
            },
        )[(2, 2)];
        assert!(from_west > from_east, "{from_west} vs {from_east}");
        // Rows grow southwards, so this one rises towards the south and faces north.
        let ramp = Grid::from_fn(5, 5, |_, y| y as f64);
        let from_north = hillshade(
            &ramp,
            |_| 1.0,
            Light {
                altitude: 45.0,
                azimuth: 0.0,
            },
        )[(2, 2)];
        let from_south = hillshade(
            &ramp,
            |_| 1.0,
            Light {
                altitude: 45.0,
                azimuth: 180.0,
            },
        )[(2, 2)];
        assert!(from_north > from_south, "{from_north} vs {from_south}");
    }

    #[test]
    fn spacing_is_read_row_by_row() {
        // One ramp, the same rise between every pair of samples: where the samples are
        // nearer on the ground the slope is steeper, and turned away from the light it is
        // darker.
        let ramp = Grid::from_fn(5, 5, |x, _| x as f64);
        let shade = hillshade(
            &ramp,
            |y| if y < 2 { 1.0 } else { 0.5 },
            Light {
                altitude: 45.0,
                azimuth: 270.0,
            },
        );
        assert!(
            shade[(2, 3)] < shade[(2, 1)],
            "{} vs {}",
            shade[(2, 3)],
            shade[(2, 1)]
        );
        let even = hillshade(
            &ramp,
            |_| 0.5,
            Light {
                altitude: 45.0,
                azimuth: 270.0,
            },
        );
        assert!((shade[(2, 3)] - even[(2, 3)]).abs() < 1e-9);
    }

    #[test]
    fn matches_the_trigonometric_form() {
        let grid = Grid::from_fn(12, 12, |x, y| ((x * 5 + y * 3) % 7) as f64 * 4.0);
        let light = Light {
            altitude: 35.0,
            azimuth: 120.0,
        };
        let shade = hillshade(&grid, |_| 1.5, light);
        let azimuth = (360.0 - light.azimuth + 90.0).to_radians();
        let zenith = (90.0 - light.altitude).to_radians();
        for y in 1..11 {
            for x in 1..11 {
                let dzdx = ((grid[(x + 1, y - 1)] + 2.0 * grid[(x + 1, y)] + grid[(x + 1, y + 1)])
                    - (grid[(x - 1, y - 1)] + 2.0 * grid[(x - 1, y)] + grid[(x - 1, y + 1)]))
                    / 12.0;
                let dzdy = ((grid[(x - 1, y + 1)] + 2.0 * grid[(x, y + 1)] + grid[(x + 1, y + 1)])
                    - (grid[(x - 1, y - 1)] + 2.0 * grid[(x, y - 1)] + grid[(x + 1, y - 1)]))
                    / 12.0;
                let slope = (dzdx * dzdx + dzdy * dzdy).sqrt().atan();
                let aspect = dzdy.atan2(-dzdx);
                let expected = 255.0
                    * (zenith.cos() * slope.cos()
                        + zenith.sin() * slope.sin() * (azimuth - aspect).cos());
                let expected = expected.clamp(0.0, 255.0);
                assert!((shade[(x, y)] - expected).abs() < 1e-9, "({x}, {y})");
            }
        }
    }

    #[test]
    fn shade_stays_in_range() {
        let mut seed = 12345_u64;
        let grid = Grid::from_fn(10, 10, |_, _| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 40) as f64
        });
        let shade = hillshade(&grid, |_| 1.0, Light::default());
        assert_eq!(shade.width(), 10);
        assert!(shade.values().iter().all(|s| (0.0..=255.0).contains(s)));
    }

    #[test]
    fn empty_grid_shades_to_nothing() {
        assert_eq!(
            hillshade(&Grid::new(0, 0), |_| 1.0, Light::default()),
            Grid::new(0, 0)
        );
    }
}
