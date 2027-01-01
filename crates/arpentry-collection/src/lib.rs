//! Collections of map features, written once and read by area in place.
//!
//! A [`Feature`] is one geographic object: a geometry in Web Mercator metres, the tags that
//! say what it is, and the zooms it may be drawn at. A [`Collection`] is a set of them
//! stored in a directory, each under an identifier its writer chose, and read back as
//! [`FeatureRef`]s that borrow from the stored bytes.
//!
//! Everything else in the pipeline talks through these two types: an importer writes
//! collections with a [`CollectionWriter`], a recipe reads some and writes one, and the
//! renderer asks a collection for what meets a tile. How a collection is laid out on disk is
//! this crate's secret, and so is the order its features are stored in -- except that the
//! order is deterministic, and that features close in space are stored close together.
//!
//! # Guarantees
//!
//! - A collection is immutable. It is built under a temporary name and published whole, so
//!   a reader sees the old collection or the new one and never a part of either.
//! - Identifiers are unique within it; the writer refuses a second feature under one.
//! - [`Collection::query`] is exact on envelopes: it returns every feature whose envelope
//!   meets the area and whose zooms meet the zooms asked for, and no other. The geometry
//!   itself is the caller's to clip.
//! - Opening checks what can be checked once. After that, reading is infallible: bytes
//!   that do not decode read as less, never as a panic.
//!
//! # Units
//!
//! Coordinates are Web Mercator metres, stored on a fixed grid of about a centimetre
//! ([`GRID`]); a geometry read back is the one written, snapped to that grid. Degrees appear
//! only at the edges: in the [`mercator`] conversions, in the header's `bounds`, and in the
//! [`text`] form.
//!
//! ```
//! use arpentry_collection::{Collection, CollectionWriter, Feature, Rect, Value, Zooms};
//! use geo::point;
//!
//! # fn main() -> Result<(), arpentry_collection::CollectionError> {
//! # let data = tempfile::tempdir()?;
//! let mut writer = CollectionWriter::create(&data.path().join("cities"))?;
//! let lausanne = Feature::new(point!(x: 737_000.0, y: 5_864_000.0).into())
//!     .with("name", Value::from("Lausanne"));
//! writer.add(1, &lausanne)?;
//! let cities = writer.finish(None)?;
//!
//! let area = Rect::new([700_000.0, 5_800_000.0], [800_000.0, 5_900_000.0]);
//! let found: Vec<u64> = cities.query(area, Zooms::ALL).map(|f| f.id()).collect();
//! assert_eq!(found, [1]);
//! assert_eq!(cities.get(1).unwrap().get("name").unwrap().as_str(), Some("Lausanne"));
//! # Ok(()) }
//! ```

// GeoJSON and Web Mercator are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod codec;
mod collection;
mod error;
mod feature;
mod grid;
mod header;
pub mod mercator;
mod publish;
pub mod text;
mod writer;

pub use arpentry_index::Rect;

pub use collection::{Collection, FeatureRef, Key};
pub use error::CollectionError;
pub use feature::{Feature, Tags, Value, ValueRef, Zooms};
pub use grid::{GRID, snap};
pub use header::{Header, Provenance};
pub use publish::check_name;
pub use writer::{Batch, CollectionWriter, Encoder};
