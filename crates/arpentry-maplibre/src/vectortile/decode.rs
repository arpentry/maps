//! Reading a tile from its bytes.
//!
//! Ported from `VectorTileDecoder.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

// Coordinates are integers of a few thousand, exact in an `f64`.
#![allow(clippy::cast_precision_loss)]

use geo::{Coord, Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon};

use super::encode::{CLOSE_PATH, LINE_TO, MOVE_TO};
use super::transform::clockwise;
use super::wire::{Cursor, Varints, Wire, as_i64, unzigzag, unzigzag_i32};
use super::{Feature, GeometryKind, Layer, Tile, Value, field};
use crate::{Error, Result};

/// Decodes a tile whole.
///
/// # Errors
///
/// [`Error::Malformed`] if the bytes are not a tile.
pub fn decode(bytes: &[u8]) -> Result<Tile> {
    TileRef::new(bytes).to_tile()
}

/// A tile read from its bytes without copying them.
///
/// Nothing is read until it is asked for: [`layers`](Self::layers) walks the tile one layer
/// at a time, and a layer that is not a tile is reported where it is met.
#[derive(Debug, Clone, Copy)]
pub struct TileRef<'a> {
    bytes: &'a [u8],
}

impl<'a> TileRef<'a> {
    #[must_use]
    pub fn new(bytes: &'a [u8]) -> Self {
        TileRef { bytes }
    }

    /// The layers, in the order they are written.
    #[must_use]
    pub fn layers(&self) -> Layers<'a> {
        Layers {
            cursor: Cursor::new(self.bytes),
            done: false,
        }
    }

    /// The tile with only the layers whose names `keep` accepts, in the order they are
    /// written.
    ///
    /// A layer is read no further than its name, and the ones kept are copied as they are
    /// written: this costs a walk over the tile's framing and a copy, where decoding the
    /// tile and encoding what is left would cost reading every feature twice.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] if the bytes are not a tile, or a layer has no name.
    pub fn retain_layers(&self, mut keep: impl FnMut(&str) -> bool) -> Result<Vec<u8>> {
        let mut kept = Vec::with_capacity(self.bytes.len());
        let mut cursor = Cursor::new(self.bytes);
        while !cursor.is_empty() {
            let start = cursor.position();
            let (number, wire) = cursor
                .tag()
                .ok_or_else(|| Error::malformed("truncated tile"))?;
            if number == field::LAYERS && wire == Wire::Bytes {
                let layer = cursor
                    .bytes()
                    .ok_or_else(|| Error::malformed("truncated layer"))?;
                if !keep(layer_name(layer)?) {
                    continue;
                }
            } else {
                cursor
                    .skip(wire)
                    .ok_or_else(|| Error::malformed("truncated tile"))?;
            }
            kept.extend_from_slice(&self.bytes[start..cursor.position()]);
        }
        Ok(kept)
    }

    /// The tile copied into an owned one.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] if the bytes are not a tile.
    pub fn to_tile(&self) -> Result<Tile> {
        let layers = self
            .layers()
            .map(|layer| layer?.to_layer())
            .collect::<Result<_>>()?;
        Ok(Tile { layers })
    }
}

/// The layers of a tile, from [`TileRef::layers`].
#[derive(Debug, Clone)]
pub struct Layers<'a> {
    cursor: Cursor<'a>,
    done: bool,
}

impl<'a> Iterator for Layers<'a> {
    type Item = Result<LayerRef<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        while !self.done && !self.cursor.is_empty() {
            let Some((number, wire)) = self.cursor.tag() else {
                self.done = true;
                return Some(Err(Error::malformed("truncated tile")));
            };
            if number == field::LAYERS && wire == Wire::Bytes {
                let Some(bytes) = self.cursor.bytes() else {
                    self.done = true;
                    return Some(Err(Error::malformed("truncated layer")));
                };
                return Some(LayerRef::parse(bytes));
            }
            if self.cursor.skip(wire).is_none() {
                self.done = true;
                return Some(Err(Error::malformed("truncated tile")));
            }
        }
        None
    }
}

/// A layer read from its bytes: its name, its tables of keys and values, and where each
/// of its features lies, all borrowed.
///
/// Parsing one reads the layer once for its tables, since a feature's tags index them,
/// and records where the features are without decoding them.
#[derive(Debug, Clone)]
pub struct LayerRef<'a> {
    name: &'a str,
    extent: u32,
    version: u32,
    pub(super) keys: Vec<&'a str>,
    pub(super) values: Vec<ValueRef<'a>>,
    features: Vec<&'a [u8]>,
}

impl<'a> LayerRef<'a> {
    /// Reads a layer message.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] if the bytes are not a layer, or a feature's tags point past
    /// the layer's tables.
    pub fn parse(bytes: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(bytes);
        let mut name = None;
        let mut extent = super::EXTENT;
        let mut version = 1;
        let mut keys = Vec::new();
        let mut values = Vec::new();
        let mut features = Vec::new();
        while !cursor.is_empty() {
            let (number, wire) = cursor
                .tag()
                .ok_or_else(|| Error::malformed("truncated layer"))?;
            match (number, wire) {
                (field::NAME, Wire::Bytes) => name = Some(string(&mut cursor, "layer name")?),
                (field::FEATURES, Wire::Bytes) => features.push(bytes_of(&mut cursor, "feature")?),
                (field::KEYS, Wire::Bytes) => keys.push(string(&mut cursor, "key")?),
                (field::VALUES, Wire::Bytes) => {
                    values.push(value(bytes_of(&mut cursor, "value")?)?);
                }
                (field::EXTENT, Wire::Varint) => extent = varint_u32(&mut cursor, "extent")?,
                (field::VERSION, Wire::Varint) => version = varint_u32(&mut cursor, "version")?,
                _ => cursor
                    .skip(wire)
                    .ok_or_else(|| Error::malformed("truncated layer"))?,
            }
        }
        let name = name.ok_or_else(|| Error::malformed("a layer has no name"))?;
        let layer = LayerRef {
            name,
            extent,
            version,
            keys,
            values,
            features,
        };
        // Checked once here, so that walking the tags of a feature cannot fail.
        for bytes in &layer.features {
            layer.feature(bytes)?;
        }
        Ok(layer)
    }

    #[must_use]
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// The number of units across the tile, which the coordinates of the features are in.
    #[must_use]
    pub fn extent(&self) -> u32 {
        self.extent
    }

    /// The version of the specification the layer was written to.
    #[must_use]
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The number of features.
    #[must_use]
    pub fn len(&self) -> usize {
        self.features.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.features.is_empty()
    }

    /// The features, in the order they are written.
    #[must_use]
    pub fn features(&self) -> Features<'_, 'a> {
        Features {
            layer: self,
            next: 0,
        }
    }

    /// The layer copied into an owned one.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] if a feature's geometry cannot be decoded.
    pub fn to_layer(&self) -> Result<Layer> {
        let features = self
            .features()
            .map(|feature| feature.to_feature())
            .collect::<Result<_>>()?;
        Ok(Layer {
            name: self.name.to_owned(),
            extent: self.extent,
            features,
        })
    }

    /// Reads a feature message and checks its tags against the tables.
    fn feature<'l>(&'l self, bytes: &'a [u8]) -> Result<FeatureRef<'l, 'a>> {
        let mut cursor = Cursor::new(bytes);
        let mut feature = FeatureRef {
            layer: self,
            id: None,
            kind: GeometryKind::Unknown,
            tags: &[],
            geometry: &[],
        };
        while !cursor.is_empty() {
            let (number, wire) = cursor
                .tag()
                .ok_or_else(|| Error::malformed("truncated feature"))?;
            match (number, wire) {
                (field::ID, Wire::Varint) => {
                    feature.id = Some(
                        cursor
                            .varint()
                            .ok_or_else(|| Error::malformed("truncated feature"))?,
                    );
                }
                (field::TAGS, Wire::Bytes) => feature.tags = bytes_of(&mut cursor, "tags")?,
                (field::GEOMETRY, Wire::Bytes) => {
                    feature.geometry = bytes_of(&mut cursor, "geometry")?;
                }
                (field::TAGS | field::GEOMETRY, Wire::Varint) => {
                    return Err(Error::malformed(
                        "a feature's tags or geometry are not packed",
                    ));
                }
                (field::TYPE, Wire::Varint) => {
                    let code = cursor
                        .varint()
                        .ok_or_else(|| Error::malformed("truncated feature"))?;
                    feature.kind = GeometryKind::from_code(code);
                }
                _ => cursor
                    .skip(wire)
                    .ok_or_else(|| Error::malformed("truncated feature"))?,
            }
        }
        let mut pairs = Varints::new(feature.tags);
        while let Some(key) = pairs.next() {
            let value = pairs
                .next()
                .ok_or_else(|| Error::malformed("a feature has a key without a value"))?;
            if usize::try_from(key).map_or(true, |key| key >= self.keys.len())
                || usize::try_from(value).map_or(true, |value| value >= self.values.len())
            {
                return Err(Error::malformed("a tag points past the layer's tables"));
            }
        }
        Ok(feature)
    }
}

/// The features of a layer, from [`LayerRef::features`].
#[derive(Debug, Clone)]
pub struct Features<'l, 'a> {
    layer: &'l LayerRef<'a>,
    next: usize,
}

impl<'l, 'a> Iterator for Features<'l, 'a> {
    type Item = FeatureRef<'l, 'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let bytes = self.layer.features.get(self.next)?;
        self.next += 1;
        // Checked when the layer was parsed.
        self.layer.feature(bytes).ok()
    }
}

impl ExactSizeIterator for Features<'_, '_> {
    fn len(&self) -> usize {
        self.layer.features.len() - self.next
    }
}

/// A feature read from its bytes: its identifier and the kind of its geometry, with its
/// tags and its geometry left packed until they are walked.
#[derive(Debug, Clone, Copy)]
pub struct FeatureRef<'l, 'a> {
    layer: &'l LayerRef<'a>,
    id: Option<u64>,
    kind: GeometryKind,
    tags: &'a [u8],
    geometry: &'a [u8],
}

impl<'l, 'a> FeatureRef<'l, 'a> {
    #[must_use]
    pub fn id(&self) -> Option<u64> {
        self.id
    }

    /// The kind of geometry the feature carries, known without decoding it.
    #[must_use]
    pub fn kind(&self) -> GeometryKind {
        self.kind
    }

    /// The tags, as the key and the value of each, in the order they are written.
    #[must_use]
    pub fn tags(&self) -> Tags<'l, 'a> {
        Tags {
            layer: self.layer,
            pairs: Varints::new(self.tags),
        }
    }

    /// The value of a tag, or `None` when the feature does not carry it.
    #[must_use]
    pub fn tag(&self, key: &str) -> Option<ValueRef<'a>> {
        self.tags().find(|(k, _)| *k == key).map(|(_, value)| value)
    }

    /// The geometry, decoded.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] if the commands are truncated, or leave no geometry: a point
    /// feature with no point, a polygon feature with no ring.
    pub fn geometry(&self) -> Result<Geometry<f64>> {
        let mut walk = Walk {
            varints: Varints::new(self.geometry),
            cursor: (0, 0),
        };
        match self.kind {
            GeometryKind::Point => walk.points(),
            GeometryKind::LineString => walk.lines(),
            GeometryKind::Polygon => walk.polygons(),
            GeometryKind::Unknown => Err(Error::malformed("a feature of unknown geometry type")),
        }
    }

    /// The feature copied into an owned one.
    ///
    /// # Errors
    ///
    /// As [`geometry`](Self::geometry).
    pub fn to_feature(&self) -> Result<Feature> {
        Ok(Feature {
            id: self.id,
            tags: self
                .tags()
                .map(|(key, value)| (key.to_owned(), value.to_value()))
                .collect(),
            geometry: self.geometry()?,
        })
    }
}

/// The tags of a feature, from [`FeatureRef::tags`].
#[derive(Debug, Clone)]
pub struct Tags<'l, 'a> {
    layer: &'l LayerRef<'a>,
    pairs: Varints<'a>,
}

impl<'a> Iterator for Tags<'_, 'a> {
    type Item = (&'a str, ValueRef<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        // Both indices were checked against the tables when the layer was parsed.
        let key = usize::try_from(self.pairs.next()?).ok()?;
        let value = usize::try_from(self.pairs.next()?).ok()?;
        Some((self.layer.keys[key], self.layer.values[value]))
    }
}

/// A tag value borrowed from a tile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValueRef<'a> {
    String(&'a str),
    Float(f32),
    Double(f64),
    Int(i64),
    Uint(u64),
    Sint(i64),
    Bool(bool),
}

impl ValueRef<'_> {
    /// The value copied into an owned one.
    #[must_use]
    pub fn to_value(&self) -> Value {
        match *self {
            ValueRef::String(s) => Value::String(s.to_owned()),
            ValueRef::Float(f) => Value::Float(f),
            ValueRef::Double(d) => Value::Double(d),
            ValueRef::Int(i) => Value::Int(i),
            ValueRef::Uint(u) => Value::Uint(u),
            ValueRef::Sint(s) => Value::Sint(s),
            ValueRef::Bool(b) => Value::Bool(b),
        }
    }
}

/// Reads a value message, which sets exactly one of its fields.
fn value(bytes: &[u8]) -> Result<ValueRef<'_>> {
    let mut cursor = Cursor::new(bytes);
    let truncated = || Error::malformed("truncated value");
    let mut value = None;
    while !cursor.is_empty() {
        let (number, wire) = cursor.tag().ok_or_else(truncated)?;
        value = Some(match (number, wire) {
            (field::STRING, Wire::Bytes) => ValueRef::String(string(&mut cursor, "value")?),
            (field::FLOAT, Wire::Fixed32) => {
                ValueRef::Float(f32::from_bits(cursor.fixed32().ok_or_else(truncated)?))
            }
            (field::DOUBLE, Wire::Fixed64) => {
                ValueRef::Double(f64::from_bits(cursor.fixed64().ok_or_else(truncated)?))
            }
            (field::INT, Wire::Varint) => {
                ValueRef::Int(as_i64(cursor.varint().ok_or_else(truncated)?))
            }
            (field::UINT, Wire::Varint) => ValueRef::Uint(cursor.varint().ok_or_else(truncated)?),
            (field::SINT, Wire::Varint) => {
                ValueRef::Sint(unzigzag(cursor.varint().ok_or_else(truncated)?))
            }
            (field::BOOL, Wire::Varint) => {
                ValueRef::Bool(cursor.varint().ok_or_else(truncated)? != 0)
            }
            _ => {
                cursor.skip(wire).ok_or_else(truncated)?;
                continue;
            }
        });
    }
    value.ok_or_else(|| Error::malformed("a value is not set"))
}

fn bytes_of<'a>(cursor: &mut Cursor<'a>, what: &str) -> Result<&'a [u8]> {
    cursor
        .bytes()
        .ok_or_else(|| Error::malformed(format!("truncated {what}")))
}

/// The name of a layer, read without reading the rest of it.
fn layer_name(bytes: &[u8]) -> Result<&str> {
    let mut cursor = Cursor::new(bytes);
    while !cursor.is_empty() {
        let (number, wire) = cursor
            .tag()
            .ok_or_else(|| Error::malformed("truncated layer"))?;
        if (number, wire) == (field::NAME, Wire::Bytes) {
            return string(&mut cursor, "layer name");
        }
        cursor
            .skip(wire)
            .ok_or_else(|| Error::malformed("truncated layer"))?;
    }
    Err(Error::malformed("a layer has no name"))
}

fn string<'a>(cursor: &mut Cursor<'a>, what: &str) -> Result<&'a str> {
    std::str::from_utf8(bytes_of(cursor, what)?)
        .map_err(|_| Error::malformed(format!("a {what} is not UTF-8")))
}

fn varint_u32(cursor: &mut Cursor<'_>, what: &str) -> Result<u32> {
    cursor
        .varint()
        .and_then(|value| u32::try_from(value).ok())
        .ok_or_else(|| Error::malformed(format!("bad {what}")))
}

/// A walk over the commands of a geometry.
struct Walk<'a> {
    varints: Varints<'a>,
    cursor: (i32, i32),
}

impl Walk<'_> {
    /// The next command and how many times it is repeated, or `None` at the end.
    fn command(&mut self) -> Option<(u64, u64)> {
        let word = self.varints.next()?;
        Some((word & 0x7, word >> 3))
    }

    /// Moves the cursor by the next pair of parameters and returns where it lands.
    fn coord(&mut self) -> Result<Coord<f64>> {
        let mut parameter = || {
            self.varints
                .next()
                .map(unzigzag_i32)
                .ok_or_else(|| Error::malformed("truncated geometry"))
        };
        let (dx, dy) = (parameter()?, parameter()?);
        self.cursor = (
            self.cursor.0.wrapping_add(dx),
            self.cursor.1.wrapping_add(dy),
        );
        Ok(Coord {
            x: f64::from(self.cursor.0),
            y: f64::from(self.cursor.1),
        })
    }

    fn points(&mut self) -> Result<Geometry<f64>> {
        let mut points = Vec::new();
        while let Some((command, count)) = self.command() {
            for _ in 0..count {
                let coord = self.coord()?;
                if command == MOVE_TO {
                    points.push(Point(coord));
                }
            }
        }
        match points.len() {
            0 => Err(Error::malformed("a point feature with no coordinates")),
            1 => Ok(points.remove(0).into()),
            _ => Ok(MultiPoint::new(points).into()),
        }
    }

    fn lines(&mut self) -> Result<Geometry<f64>> {
        let mut lines: Vec<LineString<f64>> = Vec::new();
        let mut coords: Vec<Coord<f64>> = Vec::new();
        while let Some((command, count)) = self.command() {
            if command == MOVE_TO && coords.len() > 1 {
                lines.push(LineString::new(std::mem::take(&mut coords)));
            }
            for _ in 0..count {
                let coord = self.coord()?;
                match command {
                    MOVE_TO => {
                        coords.clear();
                        coords.push(coord);
                    }
                    LINE_TO => coords.push(coord),
                    _ => {}
                }
            }
        }
        if coords.len() > 1 {
            lines.push(LineString::new(coords));
        }
        match lines.len() {
            0 => Err(Error::malformed("a line feature with no line")),
            1 => Ok(lines.remove(0).into()),
            _ => Ok(MultiLineString::new(lines).into()),
        }
    }

    /// Assembles rings into polygons: an outline winds one way and starts a polygon, a
    /// hole winds the other and belongs to the outline before it.
    fn polygons(&mut self) -> Result<Geometry<f64>> {
        let mut polygons: Vec<Polygon<f64>> = Vec::new();
        let mut shell: Option<LineString<f64>> = None;
        let mut holes: Vec<LineString<f64>> = Vec::new();
        let mut coords: Vec<Coord<f64>> = Vec::new();
        while let Some((command, count)) = self.command() {
            match command {
                MOVE_TO | LINE_TO => {
                    for _ in 0..count {
                        let coord = self.coord()?;
                        if command == MOVE_TO {
                            coords.clear();
                        }
                        coords.push(coord);
                    }
                }
                CLOSE_PATH => {
                    if coords.is_empty() {
                        return Err(Error::malformed("a ring closed before it started"));
                    }
                    coords.push(coords[0]);
                    let ring = LineString::new(std::mem::take(&mut coords));
                    if clockwise(&ring.0) {
                        if let Some(shell) = shell.take() {
                            polygons.push(Polygon::new(shell, std::mem::take(&mut holes)));
                        }
                        shell = Some(ring);
                    } else {
                        holes.push(ring);
                    }
                }
                _ => return Err(Error::malformed("an unknown geometry command")),
            }
        }
        if let Some(shell) = shell {
            polygons.push(Polygon::new(shell, holes));
        }
        match polygons.len() {
            0 => Err(Error::malformed("a polygon feature with no outline")),
            1 => Ok(polygons.remove(0).into()),
            _ => Ok(MultiPolygon::new(polygons).into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use geo::{LineString, MultiLineString, MultiPoint, MultiPolygon, Point, line_string, polygon};

    use super::super::wire::put_varint;
    use super::*;

    /// Decodes the command words of a geometry, as the specification states its examples.
    fn geometry(kind: GeometryKind, words: &[u64]) -> Geometry<f64> {
        let mut packed = Vec::new();
        for &word in words {
            put_varint(&mut packed, word);
        }
        let layer = LayerRef {
            name: "t",
            extent: 4096,
            version: 2,
            keys: vec![],
            values: vec![],
            features: vec![],
        };
        FeatureRef {
            layer: &layer,
            id: None,
            kind,
            tags: &[],
            geometry: &packed,
        }
        .geometry()
        .unwrap()
    }

    #[test]
    fn decodes_a_point() {
        assert_eq!(
            geometry(GeometryKind::Point, &[9, 50, 34]),
            Point::new(25.0, 17.0).into()
        );
    }

    #[test]
    fn decodes_a_multipoint() {
        assert_eq!(
            geometry(GeometryKind::Point, &[17, 10, 14, 3, 9]),
            MultiPoint::new(vec![Point::new(5.0, 7.0), Point::new(3.0, 2.0)]).into()
        );
    }

    #[test]
    fn decodes_a_linestring() {
        assert_eq!(
            geometry(GeometryKind::LineString, &[9, 4, 4, 18, 0, 16, 16, 0]),
            line_string![(x: 2.0, y: 2.0), (x: 2.0, y: 10.0), (x: 10.0, y: 10.0)].into()
        );
    }

    #[test]
    fn decodes_a_multilinestring() {
        assert_eq!(
            geometry(
                GeometryKind::LineString,
                &[9, 4, 4, 18, 0, 16, 16, 0, 9, 17, 17, 10, 4, 8]
            ),
            MultiLineString::new(vec![
                line_string![(x: 2.0, y: 2.0), (x: 2.0, y: 10.0), (x: 10.0, y: 10.0)],
                line_string![(x: 1.0, y: 1.0), (x: 3.0, y: 5.0)],
            ])
            .into()
        );
    }

    #[test]
    fn decodes_a_polygon() {
        assert_eq!(
            geometry(GeometryKind::Polygon, &[9, 6, 12, 18, 10, 12, 24, 44, 15]),
            polygon![(x: 3.0, y: 6.0), (x: 8.0, y: 12.0), (x: 20.0, y: 34.0)].into()
        );
    }

    #[test]
    fn decodes_a_multipolygon() {
        let square = |lo: f64, hi: f64| {
            LineString::from(vec![(lo, lo), (hi, lo), (hi, hi), (lo, hi), (lo, lo)])
        };
        assert_eq!(
            geometry(
                GeometryKind::Polygon,
                &[
                    9, 0, 0, 26, 20, 0, 0, 20, 19, 0, 15, 9, 22, 2, 26, 18, 0, 0, 18, 17, 0, 15, 9,
                    4, 13, 26, 0, 8, 8, 0, 0, 7, 15
                ]
            ),
            MultiPolygon::new(vec![
                Polygon::new(square(0.0, 10.0), vec![]),
                Polygon::new(
                    square(11.0, 20.0),
                    vec![LineString::from(vec![
                        (13.0, 13.0),
                        (13.0, 17.0),
                        (17.0, 17.0),
                        (17.0, 13.0),
                        (13.0, 13.0),
                    ])],
                ),
            ])
            .into()
        );
    }

    #[test]
    fn rejects_what_is_not_a_tile() {
        assert!(decode(b"not a tile at all").is_err());
        assert!(
            decode(&[0x1a, 0x05, 0x0a, 0x01, b't']).is_err(),
            "a truncated layer"
        );
        assert_eq!(decode(&[]).unwrap(), Tile::default());
    }

    #[test]
    fn retains_the_layers_asked_for_as_they_are_written() {
        let layer = |name: &str, x: f64| Layer {
            name: name.to_owned(),
            extent: 4096,
            features: vec![Feature {
                id: Some(7),
                tags: vec![("level".to_owned(), Value::from(name))],
                geometry: Point::new(x, 2.0).into(),
            }],
        };
        let tile = Tile {
            layers: vec![
                layer("hillshade", 1.0),
                layer("contour", 2.0),
                layer("isobath", 3.0),
            ],
        };
        let bytes = super::super::encode(&tile);
        let kept = TileRef::new(&bytes)
            .retain_layers(|name| name != "contour")
            .unwrap();
        assert_eq!(
            decode(&kept).unwrap(),
            Tile {
                layers: vec![layer("hillshade", 1.0), layer("isobath", 3.0)],
            }
        );
        assert_eq!(TileRef::new(&bytes).retain_layers(|_| true).unwrap(), bytes);
        assert!(
            TileRef::new(&bytes)
                .retain_layers(|_| false)
                .unwrap()
                .is_empty()
        );
        assert!(
            TileRef::new(&[0x1a, 0x02, 0x28, 0x01])
                .retain_layers(|_| true)
                .is_err(),
            "a layer with no name"
        );
    }
}
