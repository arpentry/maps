//! The pipeline: recipes that derive collections from collections, and the renderer that
//! draws tiles from them.
//!
//! Tiles are made in three stages, and the stages communicate only through collections:
//!
//! ```text
//!   source data ──▶ import ──▶ collections ──▶ derive ──▶ collections ──▶ render ──▶ tiles
//!                   (once)                    (recipes)                  (per tile)
//! ```
//!
//! Importing is `arpentry-import`'s. This crate is the other two, and one rule decides
//! which of them does a piece of work: **work that looks at more than one feature is a
//! recipe; everything else happens at render time.**
//!
//! - [`Recipes`] are what [`derive()`] builds: `map`, `join`, `partition` and `whole` recipes,
//!   each writing one collection. [`chains()`] turns the `generalize` blocks of a map document
//!   into recipes, one per zoom level: whole ones, or partitions for a chain that asks to be
//!   built in pieces.
//! - [`Renderer`] draws one tile from collections as a map document describes, feature by
//!   feature. [`Archive`] reads tiles made elsewhere -- relief -- [`Overzoom`] stretches
//!   those past the zoom the archive stops at, and [`Concat`] lays the tiles of several
//!   sources end to end. [`Map`] opens a document and composes the four.
//! - [`AsyncArchive`] is an exported archive read by awaiting, on a bucket or behind a
//!   blocking pool, answering its zooms as stored and the deeper ones cut from its deepest:
//!   what a server or a worker between the archive and the browser serves.
//! - [`export()`] renders every tile that holds data into an archive; a server renders each
//!   tile when it is asked for. Both run the same function over the same data, so a tile
//!   has one answer whichever way it was made.

// PMTiles and Web Mercator are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod async_archive;
mod chains;
mod clip;
mod cover;
mod derive;
mod export;
mod map;
mod overzoom;
mod properties;
mod recipes;
mod region;
mod render;
mod source;
pub mod tile;

pub use arpentry_pmtiles::{TileCoord, TileId};

pub use async_archive::AsyncArchive;
pub use chains::chains;
pub use derive::{Built, DeriveError, DeriveOptions, DeriveSummary, derive};
pub use export::{ExportError, ExportSummary, export};
pub use map::{Map, OpenError};
pub use overzoom::Overzoom;
pub use recipes::{
    Batch, Collected, JoinFn, MapFn, Outputs, Partition, PartitionFn, Probes, Recipes, Stored,
    WholeFn,
};
pub use render::Renderer;
pub use source::{Archive, Concat, Coverage, Drawn, TileError, TileSource, gzip};

/// Returns the crate version, as declared in `Cargo.toml`.
#[must_use]
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
