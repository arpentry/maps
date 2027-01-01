//! The routing archive: one file per profile, laid out so that a route reads few blocks, in
//! few rounds, and so that opening it reads little, however large the graph.
//!
//! ```text
//! header      64 bytes: where the directory and the top are, and how big
//! directory   which piece is above each rank, and which through block a path through it
//!             unpacks into; where the pages are
//! top         the separators of the largest cells, which every route climbs through
//! leaves      per leaf cell, one block: the cell
//! pieces      the separators between the leaves and the top, a connected part of the
//!             separator tree to a block
//! through     what paths through a part of the separator tree unpack into
//! tiles       per web-mercator tile, the edges a route may start or end on, and the
//!             leaves they end in
//! pages       per area of 4,096 tiles, which tile holds each
//! ```
//!
//! A leaf cell is a cell of the separator tree small enough to read whole. Every record is
//! stored once. A search from inside a leaf visits the leaf and the separators above it,
//! which lie in the pieces above the leaf and in the top. The tile a route's end was
//! found in names the leaf, and the directory the pieces, before the search starts: so
//! the search costs one round of a few reads per endpoint, and the top is read once when
//! the archive is opened.
//!
//! The directory and the top are all an opened archive holds. Until version 7 the
//! directory named every leaf and every tile, and so grew with the graph: the planet's
//! was more than an isolate's memory (`docs/routing.md` §12). Now it grows with the
//! pieces, the through blocks and the pages, which are cut by size.
//!
//! Until version 6 a leaf's block held a copy of every separator above it up to the top,
//! so that a search read one block per endpoint. The copies grew as the square of the
//! graph (`docs/routing.md` §12): a separator grows with its cell, and so do the leaves
//! under it.
//!
//! A block is deflated as a whole. Inside, the vertices' records are columns -- parent,
//! first arc, then per arc its head, weights and unpacking -- followed by the edges the
//! records' arcs stand for, oriented from the arc's lower end to its higher.

#[cfg(all(test, feature = "build"))]
mod corrupt;
#[cfg_attr(
    not(feature = "build"),
    expect(
        dead_code,
        reason = "the encoders are the writer's, and a reader without the build feature has none"
    )
)]
mod format;
#[cfg(feature = "build")]
mod write;

pub(crate) use format::{
    Block, Directory, HEADER as HEADER_LENGTH, Header, Page, SNAP_BUFFER, Span, Tile, TileKey,
};
#[cfg(feature = "build")]
pub use write::{Layout, Summary, write};
