//! Collections keyed by a `u64` that live in memory-mapped files.
//!
//! A pipeline that turns an OpenStreetMap file into geometries has to answer one question
//! several billion times: where is node 21611356? The answers do not fit in memory -- a
//! planet is some eighty gigabytes of coordinates -- and they are asked for in no
//! particular order, so streaming past them does not help either. That is the problem this
//! crate exists for, and the only one.
//!
//! Its answer is that the operating system already has a cache for data larger than memory,
//! and it is the page cache. Every collection here is a file, mapped a segment at a time and
//! addressed by arithmetic; there is no buffer pool, no eviction policy and no cache to
//! configure, because the kernel is doing all three. What is left to design is the layout,
//! and layout is what each of these types is.
//!
//! # Which one
//!
//! Each type does one thing, and they compose rather than subsume one another.
//!
//! | | keys | values | lookup |
//! |---|---|---|---|
//! | [`DenseMap`] | crowd their range, any order | fixed size | three reads, no search |
//! | [`SparseMap`] | spread thin, increasing | fixed size | a sample search, then a block |
//! | [`RecordMap`] | whatever its position map takes | variable size | its position map, then one read |
//! | [`List`] | a position you were given | fixed size | one read |
//! | [`Log`] | a position you were given | variable size | one read |
//! | [`std::collections::HashMap`] | anything, if it fits in memory | anything | one probe |
//!
//! [`Mapped`] is the odd one out: it is not a collection but a finished file, mapped whole
//! and read in place. It is what a format built once and then only read -- sorted records,
//! a packed index -- is laid over, so that the one `unsafe` mapping stays in this crate.
//!
//! [`DenseMap`] and [`SparseMap`] answer the same question and differ only in what the keys
//! look like, so [`Map`] states the question and the pipeline that fills one names none of
//! them. A planet's node identifiers crowd their range, and want a [`DenseMap`]; a county's
//! are the same identifiers with the planet's gaps left in, and want a [`SparseMap`].
//!
//! All of them find things by *what they are called*. To find things by *where they are* --
//! what overlaps this rectangle -- see `arpentry-index`, which shares nothing with this
//! crate and knows nothing about files.
//!
//! # Durability
//!
//! A collection in a file is durable when the process ends, whether or not it was closed:
//! its segments are shared mappings, and its length is written as it grows. `flush` is for
//! surviving the machine, not the process. Reopening a collection resumes it, which is how
//! an index built by an import is reused by the update that follows instead of being built
//! again.
//!
//! # Example
//!
//! The two indexes an OpenStreetMap import needs, and nothing else:
//!
//! ```
//! use arpentry_store::{DenseMap, Map, RecordMap};
//!
//! // Node identifier to position, eight bytes each.
//! let mut coordinates: DenseMap<[f64; 2]> = DenseMap::anonymous();
//! coordinates.insert(21_611_356, [6.6327, 46.5218])?;
//!
//! // Way identifier to the nodes it runs through, delta-encoded.
//! let mut references: RecordMap<Vec<u64>, _> = RecordMap::anonymous();
//! references.insert(4_001, vec![21_611_356])?;
//!
//! let way = references.get(4_001).unwrap_or_default();
//! let line: Vec<[f64; 2]> = way.iter().filter_map(|node| coordinates.get(*node)).collect();
//! assert_eq!(line, [[6.6327, 46.5218]]);
//! # Ok::<(), std::io::Error>(())
//! ```

mod list;
mod log;
mod map;
mod mapped;
mod memory;
mod record;

pub use list::List;
pub use log::Log;
pub use map::{DenseMap, Map, RecordMap, SparseMap};
pub use mapped::Mapped;
pub use record::Record;
