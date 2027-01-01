//! The formats a MapLibre map is made of, and the one document this project derives them
//! from.
//!
//! - [`vectortile`] reads and writes Mapbox Vector Tiles. Writing streams straight to
//!   bytes; reading borrows from them, so that walking a tile allocates nothing until a
//!   geometry is asked for.
//! - [`expression`] is the style specification's expression language: parsed once, walked
//!   by an analysis, or evaluated against a feature.
//! - [`style`], [`tileset`] and [`tilejson`] are the documents a renderer and a tile server
//!   read, as data that round-trips.
//! - [`map`] is the document a map is described in once, and the compilers that derive the
//!   style, the tileset and the generalization chains from it.
//!
//! ```
//! use arpentry_maplibre::vectortile::{self, Feature, Layer, Tile, Value};
//! use geo::point;
//!
//! # fn main() -> arpentry_maplibre::Result<()> {
//! let tile = Tile {
//!     layers: vec![Layer {
//!         name: "poi".into(),
//!         extent: vectortile::EXTENT,
//!         features: vec![Feature {
//!             id: Some(1),
//!             tags: vec![("name".into(), Value::String("Vaduz".into()))],
//!             geometry: point!(x: 25.0, y: 17.0).into(),
//!         }],
//!     }],
//! };
//! let bytes = vectortile::encode(&tile);
//! let layer = vectortile::TileRef::new(&bytes).layers().next().unwrap()?;
//! let feature = layer.features().next().unwrap();
//! assert_eq!(feature.tags().next(), Some(("name", vectortile::ValueRef::String("Vaduz"))));
//! assert_eq!(vectortile::decode(&bytes)?, tile);
//! # Ok(()) }
//! ```

// Mapbox, MapLibre and TileJSON are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod error;

pub mod expression;
pub mod map;
pub mod style;
pub mod tilejson;
pub mod tileset;
pub mod vectortile;

pub use error::{Error, Result};
