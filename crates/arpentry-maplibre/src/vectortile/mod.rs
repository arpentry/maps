//! Reading and writing Mapbox Vector Tiles.
//!
//! A tile is a protobuf message of layers, each a list of features whose coordinates are
//! integers in the layer's own extent and whose tags index a table of keys and values kept
//! once per layer. This module is version 2.1 of that specification, both ways:
//!
//! - [`encode()`] writes a [`Tile`] straight to bytes. Nothing is built in between: a
//!   feature's commands go to the output as its coordinates are rounded, and the key and
//!   value tables are hashed rather than searched.
//! - [`TileRef`] reads bytes without copying them. Walking its layers and features borrows
//!   the names, keys and strings from the tile, and only [`FeatureRef::geometry`] allocates,
//!   because a geometry is the one thing a reader has to build to use. [`decode()`] is the
//!   same walk copied into a [`Tile`], for a caller that wants to keep it.
//! - [`to_tile`], [`from_tile`] and [`clip`] move geometries between the coordinates of the
//!   world and those of a tile, and cut them to the tile and its border.
//!
//! Rings are wound the way the specification tells an outline from a hole, judged on the
//! rounded coordinates a decoder sees, whichever way they arrived.

mod decode;
mod encode;
mod transform;
mod wire;

use geo::Geometry;

pub use decode::{FeatureRef, Features, LayerRef, Layers, Tags, TileRef, ValueRef, decode};
pub use encode::{encode, encode_layer};
pub use transform::{clip, clip_within, drawable, from_tile, to_tile};

/// The extent a tile's coordinates are expressed in, which is the one this crate writes.
///
/// A tile declares its own, so nothing reads this to understand one; it is what a tile is
/// written with, and the unit [`BUFFER`] is a fraction of.
pub const EXTENT: u32 = 4096;

/// The border a tile carries outside its own edges, in the coordinates above.
///
/// A shape that leaves a tile has to arrive at the same place in the tile beside it, so a
/// tile is built wider than it is drawn and the surplus is the reader's to discard. How
/// wide is a single decision because tiles built two ways have to meet: a relief traced
/// from elevation and one stretched from a shallower tile abut at the zoom an archive ends
/// at, and a seam there would show only for shapes crossing a tile edge.
pub const BUFFER: u32 = 256;

/// The field numbers of the specification, named so that the reader and the writer read as
/// the schema.
mod field {
    pub(super) const LAYERS: u32 = 3;

    pub(super) const NAME: u32 = 1;
    pub(super) const FEATURES: u32 = 2;
    pub(super) const KEYS: u32 = 3;
    pub(super) const VALUES: u32 = 4;
    pub(super) const EXTENT: u32 = 5;
    pub(super) const VERSION: u32 = 15;

    pub(super) const ID: u32 = 1;
    pub(super) const TAGS: u32 = 2;
    pub(super) const TYPE: u32 = 3;
    pub(super) const GEOMETRY: u32 = 4;

    pub(super) const STRING: u32 = 1;
    pub(super) const FLOAT: u32 = 2;
    pub(super) const DOUBLE: u32 = 3;
    pub(super) const INT: u32 = 4;
    pub(super) const UINT: u32 = 5;
    pub(super) const SINT: u32 = 6;
    pub(super) const BOOL: u32 = 7;
}

/// A tile: its layers, in the order they are written.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tile {
    pub layers: Vec<Layer>,
}

/// A named list of features sharing one extent.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub name: String,
    /// The number of units across the tile, which the coordinates of the features are in.
    pub extent: u32,
    pub features: Vec<Feature>,
}

/// A geometry in tile coordinates and the tags a style reads.
///
/// The tags are a sequence rather than a map because a feature carries a handful, and
/// they are written in the order given.
#[derive(Debug, Clone, PartialEq)]
pub struct Feature {
    pub id: Option<u64>,
    pub tags: Vec<(String, Value)>,
    pub geometry: Geometry<f64>,
}

impl Feature {
    /// The value of a tag, or `None` when the feature does not carry it.
    #[must_use]
    pub fn tag(&self, key: &str) -> Option<&Value> {
        self.tags
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value)
    }
}

/// A tag value, in one of the seven types the specification stores.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Float(f32),
    Double(f64),
    Int(i64),
    Uint(u64),
    Sint(i64),
    Bool(bool),
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::String(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::String(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::Double(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Value::Int(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

/// The geometry types the specification distinguishes. A single and a multi geometry
/// share one: a point feature with two coordinates is a multipoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeometryKind {
    /// The feature carries a geometry this crate cannot write, such as a collection.
    Unknown = 0,
    Point = 1,
    LineString = 2,
    Polygon = 3,
}

impl GeometryKind {
    /// The kind a geometry is written as.
    #[must_use]
    pub fn of(geometry: &Geometry<f64>) -> Self {
        match geometry {
            Geometry::Point(_) | Geometry::MultiPoint(_) => GeometryKind::Point,
            Geometry::Line(_) | Geometry::LineString(_) | Geometry::MultiLineString(_) => {
                GeometryKind::LineString
            }
            Geometry::Polygon(_)
            | Geometry::MultiPolygon(_)
            | Geometry::Rect(_)
            | Geometry::Triangle(_) => GeometryKind::Polygon,
            Geometry::GeometryCollection(_) => GeometryKind::Unknown,
        }
    }

    fn from_code(code: u64) -> Self {
        match code {
            1 => GeometryKind::Point,
            2 => GeometryKind::LineString,
            3 => GeometryKind::Polygon,
            _ => GeometryKind::Unknown,
        }
    }
}
