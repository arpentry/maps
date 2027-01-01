//! Road routing from an archive read by range requests.
//!
//! `docs/routing.md` is the investigation behind this crate. Its argument, in short: a
//! router that answers from a file in a bucket pays for **rounds** of reads, not bytes, so
//! the reads a query needs must be known before it runs. A contraction hierarchy whose
//! order is a nested dissection -- a *customizable* contraction hierarchy -- has that
//! property: the vertices a search from `v` visits are `v`'s ancestors in the elimination
//! tree, which are the separators of the cells that hold `v`. The archive names the blocks
//! that hold them before the search starts, so a search is one round of a few reads.
//!
//! The stages, each a module:
//!
//! - [`import`] turns an OpenStreetMap PBF file into a [`Graph`] of junctions and edges with
//!   a travel time per [`Profile`], and [`overture`] does it from Overture Maps' segments;
//! - [`order`] cuts the graph recursively along small separators into a separator tree, and
//!   numbers the vertices so that every cell is a range;
//! - [`hierarchy`] contracts the graph in that order and customizes it once per profile;
//! - [`archive`] writes it all into one file per profile, and [`Router`] answers routes from
//!   one, over any [`arpentry_io::AsyncReadAt`], counting the reads and rounds it spent --
//!   and the [`Matrix`] of times between many points, which a tour is planned over;
//! - [`dijkstra`] is the reference every other answer is checked against.

pub mod archive;
#[cfg(feature = "build")]
pub mod check;
#[cfg(feature = "build")]
pub mod dijkstra;
pub mod graph;
#[cfg(feature = "build")]
mod ground;
#[cfg(feature = "build")]
pub mod hierarchy;
#[cfg(feature = "build")]
pub mod import;
#[cfg(feature = "build")]
pub mod order;
#[cfg(feature = "build")]
pub mod overture;
pub mod point;
pub mod profile;
mod router;
mod search;

pub use graph::Graph;
pub use point::Point;
pub use profile::{Class, Profile};
pub use router::{Area, AreaEdge, CONNECTIONS, Matrix, Reads, Route, Router};

/// What can go wrong building or reading a routing archive.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("i/o error")]
    Io(#[from] std::io::Error),
    #[cfg(feature = "build")]
    #[error("cannot read the OpenStreetMap file")]
    Osm(#[from] arpentry_osm::Error),
    #[cfg(feature = "build")]
    #[error("cannot read the Overture file {path}")]
    Overture {
        path: std::path::PathBuf,
        #[source]
        source: arpentry_geoparquet::Error,
    },
    /// The file is not of Overture's `segment` type: it has no `connectors`, or its
    /// positions are not in degrees.
    #[cfg(feature = "build")]
    #[error("{0} is not a file of Overture's transportation segments")]
    NotSegments(std::path::PathBuf),
    #[cfg(feature = "build")]
    #[error("cannot read the terrain: {0}")]
    Terrain(String),
    /// The archive's bytes say something its format does not allow.
    #[error("malformed archive: {0}")]
    Format(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
