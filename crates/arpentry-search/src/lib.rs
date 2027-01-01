//! Searching a map by name.
//!
//! A gazetteer over the map's own data, built once into an immutable archive and read by
//! range request, so that a reader typing into a search box is answered from the same shape
//! of thing the tiles are served from: a file in a bucket, no process, nothing to purge.
//!
//! - [`build`] writes the archive from the entries a pipeline hands it, [`entries`] reads
//!   them back, and [`rebuild`] writes an archive again with other landmarks.
//! - [`Index`] opens one over any [`arpentry_io::AsyncReadAt`] and answers a [`Query`], or
//!   says what is nearest a point: [`Index::nearest`], for a reader who clicks the map.
//!
//! ```
//! use arpentry_search::{Details, Entry, Index, Kind, Query, Viewport, build};
//!
//! # fn main() -> arpentry_search::Result<()> {
//! # let directory = tempfile::tempdir()?;
//! # let path = directory.path().join("places.gazetteer");
//! build(
//!     [Entry {
//!         names: vec!["Genève".to_owned(), "Genf".to_owned()],
//!         point: [683_000.0, 5_808_000.0],
//!         kind: Kind::Place,
//!         prominence: 6,
//!         locality: None,
//!         feature: 1,
//!         details: Details::default(),
//!     }],
//!     [],
//!     &path,
//! )?;
//!
//! # tokio::runtime::Builder::new_current_thread().build()?.block_on(async {
//! let index = Index::open(std::fs::read(&path)?).await?;
//! // Typed from Lausanne, in German, and still half typed.
//! let query = Query::new("gen", Viewport::new([750_000.0, 5_860_000.0], 10));
//! assert_eq!(index.search(&query).await?[0].name(), "Genève");
//! # Ok::<_, arpentry_search::Error>(()) })?;
//! # Ok(()) }
//! ```
//!
//! # The shape of it
//!
//! Three decisions carry the design, and `docs/search.md` has the measurements behind each.
//!
//! **The index is an archive, not a service.** `docs/serving.md` settles the tile side on an
//! immutable archive in a bucket with the generation in every URL. An index that needed a
//! process to stay up -- a search cluster, a database -- would cost a second deployment and
//! a second failure mode and give that back.
//!
//! **It is cut into shards, because it must be.** The transducer over the planet's
//! thirty-five to ninety-five million distinct names is four hundred megabytes to a
//! gigabyte, and a Worker isolate has a hundred and twenty-eight of them. So the archive is
//! cut small enough that one query fetches one shard whole. Sharding is forced, not chosen,
//! and the first build produces the planet's format over one country so that the planet
//! changes the data and not the code.
//!
//! **The hard half is ranking, not retrieval.** `hauptstrasse` names five thousand streets
//! in Switzerland alone. Prominence is computed at build time and the postings are stored in
//! its order, so a query scores a few hundred candidates rather than five thousand; the
//! weights that order them are values on the query, and tune without a rebuild.
//!
//! Ranking is also where a query decides *where the reader means*. A [`Viewport`] carries
//! two points, not one: where the map is looking, and where the reader is. The reader
//! anchors the query whenever they are still on the screen, which is what answers `pizza`
//! from a map zoomed out to a country with the pizzerias near the reader rather than near
//! the middle of the country. [`Viewport::anchor`] has the rule and the reasoning.
//!
//! And a query may say where the reader means in words: `dieci lausanne` is the pizzerias
//! called Dieci around Lausanne, not a name holding both words. So a query is read more
//! than one way -- the whole of it as a name, and a name before or after a place -- and the
//! readings compete in one ranking. A place is looked up among the places by name, which
//! the archive also holds cut by name rather than in space so that a town is found from
//! anywhere, and the name is then searched around it. `docs/search.md` §6 has the prior art
//! and the two ranking terms this adds.
//!
//! And a name nowhere near the reader is looked for where it is. When the shards at the
//! reader hold too few answers, the name is looked up in a third index, every word with
//! the shards it occurs in, and read from the nearest of those: `dieci` typed where there
//! is none finds the nearest that are, however far. `docs/search.md` §4 has why it holds
//! shards and not entries.
//!
//! # What it costs
//!
//! Measured on a 10-core Mac over 555,286 synthetic entries, the Swiss count of
//! `docs/search.md` §2, in release:
//!
//! | | |
//! | --- | --- |
//! | Archive | 27.9 MB, 50 bytes per entry, 67 shards |
//! | Build | 3 s |
//! | First keystroke on a viewport | 11 ms: four shards fetched and inflated |
//! | Every keystroke after it | 0.1 ms to 1.6 ms |
//!
//! The archive lands where §3 estimated it, so the planet should too. The query does only
//! once the shards a viewport opens are held: inflating them is the larger half of a cold
//! query, and a typeahead asks the same viewport on every keystroke, so [`Index`] keeps the
//! last few opened and the second letter costs the transducer walk alone -- which is where
//! §3's microseconds live. Against the 100 ms §1 allows end to end, that leaves room for
//! the network and for wasm being slower than this.
//!
//! The places cut by name add one shard and 2% to the real Swiss archive (22.7 MB in 67
//! shards to 23.2 MB in 68). A query naming a place costs, the first time, the reads around
//! that place: one to a few, depending on how many shards its surroundings meet.
//!
//! The words cut by key add three shards and 6% more (24.6 MB in 71). A query reads them
//! only when the shards at the reader cannot fill its answer, and then costs, the first
//! time, a words shard per word and the two shards nearest the reader that hold the name.
//!
//! # What is not here yet
//!
//! The entries themselves: the `places` recipe that turns named features into candidates,
//! the `locality` join that gives each one its municipality, and the merge that collapses a
//! street's segments into one entry are steps 1 to 3 of `docs/search.md` §5, and belong to
//! the pipeline rather than to the format. So are the addresses, each an entry of its own
//! where the source publishes them as points, reverse geocoding, which is a spatial query
//! sharing only the entries, and choosing which language an answer renders in.

// OpenStreetMap and Web Mercator are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod archive;
mod builder;
mod codec;
mod details;
mod entry;
mod error;
mod hours;
mod index;
mod normalize;
mod query;
mod rank;
mod reading;
mod shard;
mod whole;

/// The width of the world in Web Mercator metres, which is also its height.
///
/// Declared here because the archive's quadtree, a shard's packed points and the ranking's
/// sense of how far is far are three uses of one fact, and a fact stated three times is a
/// fact that can disagree with itself.
pub(crate) const WORLD: f64 = 40_075_016.686;

pub use arpentry_index::Rect;
pub use arpentry_io::{AsyncReadAt, ReadAt};

pub use builder::{Summary, build, rebuild};
pub use details::{Access, Address, Article, Category, Details, Identifiers, Reservation};
pub use entry::{Entry, Kind};
pub use error::{Error, Result};
pub use hours::{Dates, Hours, Operator, Rule, Schedule, Span, State, Weekdays};
pub use index::Index;
pub use normalize::normalize;
pub use query::{Answer, Query, Viewport};
pub use rank::{Match, Weights};
pub use whole::entries;
