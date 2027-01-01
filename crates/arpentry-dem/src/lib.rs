//! Digital elevation models: reading them, and deriving relief from them.
//!
//! Everything here works on a [`Grid`]: a rectangle of `f64` samples in row-major order,
//! where the sample at `(x, y)` is a value -- an elevation in metres, a depth, a shade --
//! and its position is its index. A grid says nothing about where on the ground it lies;
//! whatever reads it in knows, and whatever draws from it maps the coordinates back.
//!
//! # Reading elevation
//!
//! - [`geotiff::GeoTiff`] samples a GeoTIFF over a Web Mercator rectangle, reprojecting
//!   and interpolating so that the grid it returns lines up with a map tile.
//! - [`Encoding`] decodes the pixels of a terrain tile -- Terrain-RGB or Terrarium -- into
//!   elevations, and encodes them back.
//! - [`terrain::decode`] decodes a whole terrain tile's image into a grid, and
//!   [`terrain::Terrain`] reads the elevation of points from an archive of them.
//!
//! # Deriving relief
//!
//! Each of these takes a grid and returns something else; none of them knows about the
//! others, and they compose in whatever order a map needs.
//!
//! - [`contour_lines`] and [`contour_polygons`] trace levels through a grid with marching
//!   squares, all the levels of a map in one sweep.
//! - [`hillshade()`] lights a grid from a direction and returns the shade of every sample.
//! - [`Grid::map`] is every per-sample transform: clamping, inverting, scaling.
//!
//! Smoothing a contour is `geo::ChaikinSmoothing`, which is the algorithm the Java module
//! carried and does not need carrying twice.
//!
//! # Example
//!
//! ```
//! use arpentry_dem::{Grid, Light, contour_lines, hillshade};
//!
//! // A single peak in the middle of a flat grid.
//! let grid = Grid::from_fn(5, 5, |x, y| if x == 2 && y == 2 { 100.0 } else { 0.0 });
//! let lines = contour_lines(&grid, &[25.0, 50.0, 75.0]);
//! assert_eq!(lines.len(), 3);
//! assert!(lines.iter().all(|level| level.len() == 1 && level[0].is_closed()));
//!
//! // The shadow it casts, as the outline of the ground the light does not reach.
//! let shade = hillshade(&grid, |_| 30.0, Light::default());
//! let shadows = contour_lines(&shade.map(|s| 255.0 - s), &[128.0]);
//! assert!(!shadows[0].is_empty());
//! ```

// Grid indices, pixel positions and integer samples become `f64` throughout this crate; a
// grid never approaches the 2^53 samples, nor an elevation the 2^53 metres, at which that
// conversion loses precision.
#![allow(clippy::cast_precision_loss)]
// GeoTIFF, WGS 84 and Web Mercator are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod contour;
mod encoding;
pub mod geotiff;
mod grid;
mod hillshade;
pub mod mercator;
pub mod terrain;

pub use contour::{contour_lines, contour_polygons};
pub use encoding::Encoding;
pub use grid::Grid;
pub use hillshade::{Light, hillshade};
