//! Describing what a map links to.
//!
//! OpenStreetMap does not describe a castle; it says which Wikidata item does. This crate
//! builds, from the Wikidata and Commons dumps, an immutable archive of the items a map's
//! features link to, keyed by item, and reads it by range request -- so that the card a
//! reader opens on a place is answered from the same shape of thing the tiles and the
//! gazetteer are: a file in a bucket, no process, nothing to purge.
//!
//! - [`References`] counts the items a map links to.
//! - [`build()`] reads the [`Dumps`] once each and writes the archive.
//! - [`landmarks()`] reads the things many wikis write about out of the Wikidata dump, with
//!   where they are, which is how a gazetteer learns what the world knows by name.
//! - [`Items`] opens one over any [`arpentry_io::AsyncReadAt`] and answers an item with its
//!   [`Item`].
//!
//! ```
//! use arpentry_wikidata::{Dumps, Items, References, build};
//!
//! # fn main() -> arpentry_wikidata::Result<()> {
//! # let directory = tempfile::tempdir()?;
//! # let path = directory.path().join("switzerland.items");
//! let wikidata = r#"[
//! {"type":"item","id":"Q72","labels":{"de":{"value":"Zürich"}}}
//! ]"#;
//! let references: References = [72].into_iter().collect();
//! let dumps = Dumps {
//!     wikidata: Box::new(wikidata.as_bytes()),
//!     commons: Box::new(&b"[]"[..]),
//!     link_targets: Box::new(&b""[..]),
//!     category_links: Box::new(&b""[..]),
//! };
//! build(&references, &["de".to_owned()], dumps, &path)?;
//!
//! # tokio::runtime::Builder::new_current_thread().build()?.block_on(async {
//! let items = Items::open(std::fs::read(&path)?).await?;
//! let zurich = items.get(72).await?.expect("linked to");
//! assert_eq!(zurich.labels[0].text, "Zürich");
//! # Ok::<_, arpentry_wikidata::Error>(()) })?;
//! # Ok(()) }
//! ```
//!
//! `docs/wikidata.md` has the measurements and the decisions: dumps only, so Switzerland
//! and the planet are built by the same steps; no fact whose value is another item, so one
//! pass over each dump suffices; and no picture without a licence the page can credit.

// OpenStreetMap, Wikidata and Wikipedia are names, not items to put in backticks.
#![allow(clippy::doc_markdown)]

mod archive;
mod build;
mod codec;
mod dump;
mod error;
mod item;
mod landmark;
mod licence;
mod references;
mod related;
mod sql;

pub use archive::Items;
pub use build::{Dumps, Summary, build};
pub use error::{Error, Result};
pub use item::{Date, Image, Item, Localized, Population, Precision, Related, Relation, Role};
pub use landmark::{Landmark, landmarks};
pub use licence::Licence;
pub use references::References;
