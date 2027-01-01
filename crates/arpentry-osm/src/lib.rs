//! Readers for the OpenStreetMap formats.
//!
//! The crate reads the three files an OpenStreetMap pipeline is fed -- a `.osm.pbf` extract,
//! a `.osm` or `.osc` XML document, and the `state.txt` of a replication server -- and hands
//! back one model, so that a caller reading whichever file it is given writes the loop once.
//!
//! ```no_run
//! use arpentry_osm::{Entity, pbf};
//!
//! # fn main() -> Result<(), arpentry_osm::Error> {
//! let reader = pbf::Reader::open("monaco.osm.pbf")?;
//! let mut nodes = 0;
//! for entity in reader.entities() {
//!     if let Entity::Node(_) = entity? {
//!         nodes += 1;
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! The example above is the ergonomic path, which copies each entity into the owned model.
//! For a file of any size, read blocks instead and walk their borrowed views: a tag is then
//! a `&str` into the block's own string table, and nothing is allocated per entity. A
//! [`pbf::Reader`] hands out blocks by number, so any thread pool can decode them at once.
//!
//! Geometries are built separately from reading, by a [`geometry::GeometryBuilder`] that the
//! entities of a file are fed through in order.

mod error;
mod model;

pub mod geometry;
pub mod pbf;
pub mod state;
pub mod xml;

pub use error::{Error, Format, Result};
pub use model::{
    Bound, Change, ChangeKind, Coord, Entity, Header, Info, Member, MemberKind, Node, Relation,
    State, Tags, Way,
};
