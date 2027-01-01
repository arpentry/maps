//! Building the geometry of the entities of a file.
//!
//! A file names geometry rather than carrying it: a way lists node identifiers, and a
//! relation lists way identifiers. Rebuilding a shape therefore needs what came earlier in
//! the file, which is what a [`Store`] holds and what makes this a separate pass from
//! reading.
//!
//! ```no_run
//! use arpentry_osm::{geometry::GeometryBuilder, pbf};
//!
//! # fn main() -> Result<(), arpentry_osm::Error> {
//! let reader = pbf::Reader::open("monaco.osm.pbf")?;
//! let mut builder = GeometryBuilder::new();
//! for entity in reader.entities() {
//!     let entity = entity?;
//!     if let Some(geometry) = builder.build(&entity) {
//!         println!("{:?}", geometry);
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! Entities must be fed in file order -- nodes, then ways, then relations -- because the
//! store is filled and read by the same pass: a way can only be built once its nodes have
//! been seen.
//!
//! That ordering is what a single pass costs. Reading a file of any size wants two passes
//! instead -- one filling the store, one reading it -- and neither needs an order, so both
//! parallelise freely over [`pbf::Reader`](crate::pbf::Reader).
//!
//! Geometries are produced in the coordinate reference system of the file, which is always
//! WGS 84. Reprojecting them is one call on the result -- `geometry.map_coords(..)` from the
//! `geo` crate -- so this module offers no projection of its own to forward it to.
//!
//! Ported from `EntityGeometryBuilder.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

mod relation;

use std::borrow::Cow;
use std::collections::HashMap;

use geo::{Geometry, LineString, MultiPolygon, Point, Polygon};

use crate::model::{Coord, Entity, Tags, Way};

/// What a builder needs to know about the entities that came earlier in the file.
///
/// Reading a planet is what makes this a trait rather than a pair of maps: nine billion node
/// coordinates do not fit in memory, so an import backs them with a file or a database, and
/// nothing else about the builder has to change.
pub trait Store {
    /// Returns the position of a node, or `None` if the file has not described it.
    fn coord(&self, node: i64) -> Option<Coord>;

    /// Returns the positions of several nodes, in the order asked.
    ///
    /// The default probes them one at a time, which is what an in-memory store wants. A
    /// store that answers over a network or a database should override it: building the line
    /// of a way asks for every node of that way at once, so this is the call that decides
    /// whether a way costs one round trip or a hundred.
    fn coords(&self, nodes: &[i64]) -> Vec<Option<Coord>> {
        nodes.iter().map(|node| self.coord(*node)).collect()
    }

    /// Returns the nodes of a way, or `None` if the file has not described it.
    fn refs(&self, way: i64) -> Option<Cow<'_, [i64]>>;
}

/// A [`Store`] that a pass over a file can fill as it goes.
///
/// Kept apart from [`Store`] so that a caller reading against an already populated store
/// does not write back into it.
pub trait StoreMut: Store {
    /// Records the position of a node.
    fn put_coord(&mut self, node: i64, coord: Coord);

    /// Records the nodes of a way.
    fn put_refs(&mut self, way: i64, refs: &[i64]);
}

/// A [`StoreMut`] that keeps everything in memory, for files that fit.
#[derive(Debug, Default, Clone)]
pub struct MemoryStore {
    coords: HashMap<i64, Coord>,
    refs: HashMap<i64, Vec<i64>>,
}

impl MemoryStore {
    /// Creates an empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Store for MemoryStore {
    fn coord(&self, node: i64) -> Option<Coord> {
        self.coords.get(&node).copied()
    }

    fn refs(&self, way: i64) -> Option<Cow<'_, [i64]>> {
        self.refs
            .get(&way)
            .map(|refs| Cow::Borrowed(refs.as_slice()))
    }
}

impl StoreMut for MemoryStore {
    fn put_coord(&mut self, node: i64, coord: Coord) {
        self.coords.insert(node, coord);
    }

    fn put_refs(&mut self, way: i64, refs: &[i64]) {
        self.refs.insert(way, refs.to_vec());
    }
}

/// Builds the geometry of the entities it is fed.
///
/// `None` means the entity has no geometry to build: the two entities that describe the file
/// rather than a feature of the map, and a relation that does not describe an area. It never
/// means the geometry failed -- a shape that could not be assembled comes back empty, so a
/// caller can tell "could not be built" from "does not have one" without a third state.
#[derive(Debug, Clone, Default)]
pub struct GeometryBuilder<S = MemoryStore> {
    store: S,
}

impl GeometryBuilder<MemoryStore> {
    /// Creates a builder that keeps what it records in memory.
    #[must_use]
    pub fn new() -> Self {
        Self {
            store: MemoryStore::new(),
        }
    }
}

impl<S: Store> GeometryBuilder<S> {
    /// Creates a builder over the provided store.
    pub fn with_store(store: S) -> Self {
        Self { store }
    }

    /// Returns the store the builder reads from.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Consumes the builder and returns the store, which a later pass can read from.
    pub fn into_store(self) -> S {
        self.store
    }

    /// Builds the geometry of an entity from what the store already holds, recording nothing.
    ///
    /// Use it for a second pass over a store an earlier pass filled; a single pass over a
    /// file wants [`build`](Self::build) instead.
    pub fn geometry(&self, entity: &Entity) -> Option<Geometry<f64>> {
        match entity {
            Entity::Node(node) => Some(Geometry::Point(Point::from(node.coord?))),
            Entity::Way(way) => Some(way_geometry(&self.store, way)),
            Entity::Relation(relation) if relation::is_area(&relation.tags) => Some(
                Geometry::MultiPolygon(relation::multi_polygon(&self.store, relation)),
            ),
            Entity::Relation(_) | Entity::Header(_) | Entity::Bound(_) => None,
        }
    }
}

impl<S: StoreMut> GeometryBuilder<S> {
    /// Records what later entities will need to build their geometry: the position of every
    /// node, and the nodes of every way.
    pub fn record(&mut self, entity: &Entity) {
        match entity {
            Entity::Node(node) => {
                if let Some(coord) = node.coord {
                    self.store.put_coord(node.id, coord);
                }
            }
            Entity::Way(way) => self.store.put_refs(way.id, &way.refs),
            // Nothing a relation, a header or the bounds holds is needed by a later geometry.
            Entity::Relation(_) | Entity::Header(_) | Entity::Bound(_) => {}
        }
    }

    /// Records the entity and builds its geometry, which is the single-pass path over a file.
    pub fn build(&mut self, entity: &Entity) -> Option<Geometry<f64>> {
        self.record(entity);
        self.geometry(entity)
    }
}

/// Builds the geometry of a way: a line, or an area when the line closes.
fn way_geometry(store: &impl Store, way: &Way) -> Geometry<f64> {
    let line = line_string(store, &way.refs);
    // A closed way is an area unless its tags say it is a linear feature, in which case it
    // is a loop, e.g. a roundabout. See https://wiki.openstreetmap.org/wiki/Way
    if !is_ring(&line) || is_linear_feature(&way.tags) {
        return Geometry::LineString(line);
    }
    match relation::repaired(&Polygon::new(line.clone(), Vec::new())) {
        polygons if polygons.is_empty() => Geometry::LineString(line),
        mut polygons if polygons.len() == 1 => Geometry::Polygon(polygons.remove(0)),
        polygons => Geometry::MultiPolygon(MultiPolygon::new(polygons)),
    }
}

/// Whether the tags say the way is a line even though it closes.
fn is_linear_feature(tags: &Tags) -> bool {
    tags.contains_key("railway") || tags.contains_key("highway") || tags.contains_key("barrier")
}

/// Whether the line closes and encloses an area, which takes three distinct positions.
pub(crate) fn is_ring(line: &LineString<f64>) -> bool {
    line.0.len() >= 4 && line.is_closed()
}

/// Builds the line of a sequence of nodes.
///
/// Nodes the file never described are skipped, and consecutive duplicate positions are
/// collapsed: a ring that repeats a position is not one the boolean operations accept.
pub(crate) fn line_string(store: &impl Store, nodes: &[i64]) -> LineString<f64> {
    let mut coords: Vec<Coord> = Vec::with_capacity(nodes.len());
    for coord in store.coords(nodes).into_iter().flatten() {
        if coords.last() != Some(&coord) {
            coords.push(coord);
        }
    }
    LineString::new(coords)
}
