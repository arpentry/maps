//! The entries a gazetteer is built from, out of a source's features tagged as OpenStreetMap
//! tags them: its import, or Overture's features said in its tags.
//!
//! [`arpentry_search`] owns the archive: how a gazetteer is stored and queried. This crate
//! owns the other half, which is the question that has nothing to do with transducers --
//! **what deserves an entry, what it is called, and how much it matters** -- and it answers
//! it in the shape the rest of the pipeline already has:
//!
//! - [`recipes()`] builds the [`PLACES`] collection out of the points, the lines and the
//!   areas of a [`Source`], and [`ADDRESSES`] beside it for a source whose addresses are
//!   points of their own. Each is an ordinary collection, so `arpentry cat` prints it and
//!   `arpentry info` describes it, and everything up to the archive is inspectable with the
//!   tools that already exist.
//! - [`entries`] reads such a collection back as the [`Entry`](arpentry_search::Entry)
//!   values [`arpentry_search::build`] takes.
//! - [`known`] finds among them what the world knows by name, out of a collection of
//!   [`landmark`]s.
//!
//! The two are one contract, which is why they are one crate: the tags the recipes write
//! are the tags the intake reads, and splitting them would put that agreement in two places
//! and let it drift.
//!
//! ```text
//! arpentry derive map/map.js data       # osm.* -> places.{point,line,area} -> places
//! arpentry index data/places switzerland.gazetteer
//! ```

// OpenStreetMap is a name, not an item to put in backticks.
#![allow(clippy::doc_markdown)]

mod classify;
mod details;
mod hours;
mod intake;
mod landmarks;
mod recipes;

pub use intake::entries;
pub use landmarks::{LANDMARKS, LEAST_SITELINKS, known, landmark};
pub use recipes::{Origin, Source, recipes};

/// The collection the recipes write and the index reads.
pub const PLACES: &str = "places";

/// The addresses that are entries, which the index reads beside [`PLACES`]: a collection
/// apart, because [`PLACES`] is made by a recipe that holds every candidate at once, and a
/// source that publishes its addresses has more of them than of everything else together.
pub const ADDRESSES: &str = "places.address";

/// What a business listing says it is, in its source's own word, where no key of
/// OpenStreetMap's says it: Overture's `home_service` or `attorney_or_law_firm`, or `place`
/// for one that says no more than that it is one. A feature carrying it is a point of
/// interest, found by its name, that no map draws.
pub const LISTED: &str = "_listed";

/// What the entry is, as [`classify`] named it.
///
/// Internal, like every tag whose key begins with an underscore: a recipe and a filter read
/// it, and rendering never writes it into a tile. The names an entry is found by are not
/// internal -- they are the OpenStreetMap keys they arrived as, so that `cat` prints
/// something a person can read.
pub const KIND: &str = "_kind";

/// The zoom a map would first write this name at, which is what prominence means.
pub const PROMINENCE: &str = "_prominence";

/// The municipality the entry stands in, which is what tells two `Hauptstrasse` apart.
pub const LOCALITY: &str = "_locality";

/// The identifier of the feature the tiles draw, so a result can be selected or flown to.
///
/// Carried explicitly because the merge that collapses a street's segments numbers what it
/// returns by position, so the entry's own identifier is no longer the feature's.
pub const FEATURE: &str = "_feature";

/// The time zone a feature's opening hours are written in, as the IANA database names it:
/// `Europe/Zurich`.
///
/// OpenStreetMap states it on the boundaries rather than on each feature -- the country
/// and, where it differs, a municipality such as Büsingen -- so the recipes copy it from
/// the deepest boundary that holds the feature and says, and only onto a feature that has
/// hours to read in it.
pub const ZONE: &str = "_zone";
