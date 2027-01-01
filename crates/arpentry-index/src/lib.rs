//! Spatial indexes over rectangles.
//!
//! A spatial index answers one question: of everything I hold, what could meet this
//! rectangle? It answers with candidates, not with truth. The caller tests the geometries
//! that come back, because an index that knew about geometries would have to know about
//! every kind of geometry, and would be a geometry library with a tree in it.
//!
//! That is the whole vocabulary here: rectangles, and structures that find them. Nothing in
//! this crate knows what a coordinate means, which reference system it is in, or what the
//! values it indexes are.
//!
//! An index here finds things by *where they are*. The maps of `arpentry-store` find things
//! by *what they are called*, and the two never meet: this crate holds no files, and that
//! one holds no geometry.
//!
//! # Which one
//!
//! - [`RTree`] is built by inserting and changed by removing, and lives in memory. It is
//!   the index for the middle of a pipeline, where what is indexed is still being decided.
//! - [`PackedRTree`] is built once, from entries in an order the caller chose, and then
//!   only read. It is one array with no pointers, so the bytes [`pack`] writes can be
//!   stored in a file and searched by mapping it, with nothing rebuilt. Its entries are on
//!   an integer grid and carry a range of levels a search can be narrowed by.
//!
//! [`hilbert()`] is the order a packed tree wants its entries in.
//!
//! ```
//! use arpentry_index::{RTree, Rect};
//!
//! let mut tree = RTree::new();
//! tree.insert(Rect::new([0.0, 0.0], [2.0, 2.0]), "a park");
//! tree.insert(Rect::new([5.0, 5.0], [6.0, 6.0]), "a pond");
//!
//! let near = Rect::new([1.0, 1.0], [3.0, 3.0]);
//! let found: Vec<&str> = tree.search(near).map(|(_, name)| *name).collect();
//! assert_eq!(found, ["a park"]);
//! ```

mod hilbert;
mod packed;
mod rect;
mod rtree;

pub use hilbert::hilbert;
pub use packed::{Entry, PackedRTree, Search as PackedSearch, pack};
pub use rect::Rect;
pub use rtree::{RTree, Search};
