//! Reading an OpenStreetMap PBF file.
//!
//! A PBF file is a sequence of independently compressed blocks, each holding either the
//! header that describes the file or up to 8000 entities. Blocks are the unit of
//! parallelism: decoding one reads nothing but that block.
//!
//! # Reading a file
//!
//! [`Reader`] is the way in. Opening one indexes the file -- a walk over the block headers
//! that skips the payloads -- after which blocks are asked for by number and decoded on any
//! thread. Where a file cannot be seeked, [`stream`] reads it straight through instead, more
//! slowly and without parallelism.
//!
//! ```no_run
//! # fn main() -> Result<(), arpentry_osm::Error> {
//! use arpentry_osm::pbf::Reader;
//!
//! let reader = Reader::open("monaco.osm.pbf")?;
//! for entity in reader.entities() {
//!     println!("{:?}", entity?.id());
//! }
//! # Ok(()) }
//! ```
//!
//! # Views, not copies
//!
//! The example above copies each entity into the owned model. For a file of any size, take
//! the blocks instead: a [`DataBlock`] hands out borrowed views, where a tag is a `&str`
//! into the block's own string table. Walking one allocates nothing, and a caller copies
//! only what it decides to keep, into whatever shape it keeps it in.
//!
//! ```no_run
//! # fn main() -> Result<(), arpentry_osm::Error> {
//! # use arpentry_osm::pbf::{DataBlock, Reader};
//! let reader = Reader::open("monaco.osm.pbf")?;
//! for block in reader.blocks() {
//!     for node in block?.data().into_iter().flat_map(DataBlock::nodes) {
//!         for (key, value) in node.tags() {
//!             println!("{} {key}={value}", node.id());
//!         }
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! # Reading in parallel
//!
//! [`Reader::block`] takes `&self`, so a reader is shared, not divided: any pool can drive
//! it. With the `rayon` feature, [`Reader::par_blocks`] is one already written.

mod blob;
mod block;
#[rustfmt::skip]
mod reader;
mod wire;

pub use arpentry_io::ReadAt;
pub use blob::Decoder;
pub use block::{
    DataBlock, MemberRef, NodeRef, Nodes, RelationRef, Relations, TagPairs, TagsRef, WayRef, Ways,
};
pub use reader::{Blocks, Reader, Stream, stream};

use crate::error::Result;
use crate::model::{Bound, Entity, Header};

/// One block of a PBF file.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// The first block of the file, which describes it.
    Header(HeaderBlock),
    /// A block of entities.
    Data(DataBlock),
}

impl Block {
    /// The entities of the block, if it carries any.
    #[must_use]
    pub fn data(&self) -> Option<&DataBlock> {
        match self {
            Block::Data(block) => Some(block),
            Block::Header(_) => None,
        }
    }

    /// Copies the block into owned entities, in file order.
    #[must_use]
    pub fn to_entities(&self) -> Vec<Entity> {
        match self {
            Block::Header(block) => block.to_entities(),
            Block::Data(block) => block.to_entities(),
        }
    }
}

/// The block that describes the file.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HeaderBlock {
    /// Where the file came from and how far its replication has run.
    pub header: Header,
    /// The area the file covers, which a writer may leave out.
    pub bound: Option<Bound>,
}

impl HeaderBlock {
    /// Copies the block into owned entities, in file order.
    #[must_use]
    pub fn to_entities(&self) -> Vec<Entity> {
        let mut entities = vec![Entity::Header(self.header.clone())];
        entities.extend(self.bound.map(Entity::Bound));
        entities
    }
}

/// Flattens blocks into the entities they hold.
///
/// One adapter for both sources, so that whichever way a file was opened, the entities come
/// out the same.
///
/// ```no_run
/// # fn main() -> Result<(), arpentry_osm::Error> {
/// let stdin = std::io::stdin().lock();
/// for entity in arpentry_osm::pbf::Entities::new(arpentry_osm::pbf::stream(stdin)) {
///     println!("{:?}", entity?.id());
/// }
/// # Ok(()) }
/// ```
#[derive(Debug)]
pub struct Entities<I> {
    blocks: I,
    pending: std::vec::IntoIter<Entity>,
}

impl<I: Iterator<Item = Result<Block>>> Entities<I> {
    /// Flattens a sequence of blocks.
    pub fn new(blocks: I) -> Self {
        Entities {
            blocks,
            pending: Vec::new().into_iter(),
        }
    }
}

impl<I: Iterator<Item = Result<Block>>> Iterator for Entities<I> {
    type Item = Result<Entity>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(entity) = self.pending.next() {
                return Some(Ok(entity));
            }
            match self.blocks.next()? {
                Ok(block) => self.pending = block.to_entities().into_iter(),
                Err(e) => return Some(Err(e)),
            }
        }
    }
}
