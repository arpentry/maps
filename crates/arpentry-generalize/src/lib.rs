//! Geometry at a scale.
//!
//! A map drawn at a small scale cannot show what the data holds: a field is a speck, a
//! street is a hair, and ten thousand buildings are one grey smear. Generalizing is deciding
//! what to show instead, and this crate is the geometry of that decision, as pure functions:
//!
//! - [`simplify()`] drops the vertices a reader could not see, and the shapes that collapse.
//! - [`simplify_preserving`] drops them without letting what is left cross itself or its
//!   neighbours, and keeps every shape it is given.
//! - [`merge_areas`] fuses neighbouring areas into the region they read as.
//! - [`merge_lines`] joins lines that continue one another into one line.
//! - [`too_short`] tells which lines are too short to keep: the short ones that join no two
//!   others.
//! - [`collapse_parallel`] draws once two lines that run side by side, as the carriageways
//!   of a road do, and [`strokes`] follows a line through the junctions it runs straight
//!   through: a network as a small scale draws it. [`short_strokes`] tells which lines
//!   are on a stroke too short to keep.
//! - [`label_point`] places the one point a label or an icon stands on.
//! - [`area`] and [`length`] measure what survives, so that a caller can drop what is too
//!   small to see.
//!
//! Nothing here knows about scale itself. Every distance and area is in the units of the
//! geometry it is given, and turning "one pixel at zoom 9" into metres is the caller's
//! business: the functions stay the same whatever projection or zoom they serve, and a test
//! can drive them with unit squares.
//!
//! Nothing here knows about features either. Deciding which geometries belong together --
//! the same land use, the same road class -- is a question about attributes, and belongs to
//! whoever holds them. What arrives here is already a group.

mod label;
mod lines;
mod measure;
mod merge;
mod network;
mod preserve;
mod repair;
mod simplify;

pub use label::label_point;
pub use lines::{merge_lines, too_short};
pub use measure::{area, length};
pub use merge::{Corners, merge_areas, merge_areas_with};
pub use network::{Flow, collapse_parallel, short_strokes, strokes};
pub use preserve::simplify_preserving;
pub use repair::repair;
pub use simplify::simplify;
