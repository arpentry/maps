//! Writing a tile.
//!
//! Ported from `VectorTileEncoder.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

// Tile coordinates lie a few thousand units either side of the tile, far within `i32`.
#![allow(clippy::cast_possible_truncation)]

use std::collections::HashMap;
use std::hash::Hash;

use geo::{Coord, Geometry, LineString, Polygon};

use super::transform::clockwise;
use super::wire::{from_i64, put_bytes, put_f32, put_f64, put_u64, put_varint, zigzag, zigzag_i32};
use super::{Feature, GeometryKind, Layer, Tile, Value, field};

/// The version of the specification the tiles are written to.
const VERSION: u64 = 2;

/// The commands of the specification: a move, a run of lines, and a close.
pub(super) const MOVE_TO: u64 = 1;
pub(super) const LINE_TO: u64 = 2;
pub(super) const CLOSE_PATH: u64 = 7;

/// Encodes a tile.
#[must_use]
pub fn encode(tile: &Tile) -> Vec<u8> {
    let mut bytes = Vec::new();
    for layer in &tile.layers {
        encode_layer(layer, &mut bytes);
    }
    bytes
}

/// Appends a layer to the bytes of a tile.
///
/// A tile is its layers one after another, so a producer that builds them one at a time
/// -- a query per layer, say -- appends each as it is done, and needs no tile in memory.
pub fn encode_layer(layer: &Layer, tile: &mut Vec<u8>) {
    let mut keys = Table::default();
    let mut values = Table::default();
    let mut body = Vec::new();
    let mut scratch = Scratch::default();

    put_bytes(&mut body, field::NAME, layer.name.as_bytes());
    for feature in &layer.features {
        scratch.feature.clear();
        encode_feature(feature, &mut keys, &mut values, &mut scratch);
        put_bytes(&mut body, field::FEATURES, &scratch.feature);
    }
    for key in &keys.entries {
        put_bytes(&mut body, field::KEYS, key.as_bytes());
    }
    for value in &values.entries {
        scratch.packed.clear();
        encode_value(*value, &mut scratch.packed);
        put_bytes(&mut body, field::VALUES, &scratch.packed);
    }
    put_u64(&mut body, field::EXTENT, u64::from(layer.extent));
    put_u64(&mut body, field::VERSION, VERSION);

    put_bytes(tile, field::LAYERS, &body);
}

/// The buffers a feature is assembled in before its length is known, kept across the
/// features of a layer.
#[derive(Default)]
struct Scratch {
    feature: Vec<u8>,
    packed: Vec<u8>,
}

fn encode_feature<'a>(
    feature: &'a Feature,
    keys: &mut Table<&'a str>,
    values: &mut Table<Key<'a>>,
    scratch: &mut Scratch,
) {
    let out = &mut scratch.feature;
    if let Some(id) = feature.id {
        put_u64(out, field::ID, id);
    }
    if !feature.tags.is_empty() {
        scratch.packed.clear();
        for (key, value) in &feature.tags {
            put_varint(&mut scratch.packed, u64::from(keys.index(key)));
            put_varint(
                &mut scratch.packed,
                u64::from(values.index(Key::from(value))),
            );
        }
        put_bytes(out, field::TAGS, &scratch.packed);
    }
    put_u64(out, field::TYPE, GeometryKind::of(&feature.geometry) as u64);
    scratch.packed.clear();
    Pen::new(&mut scratch.packed).geometry(&feature.geometry);
    if !scratch.packed.is_empty() {
        put_bytes(out, field::GEOMETRY, &scratch.packed);
    }
}

/// The distinct keys, or the distinct values, of a layer, in order of first use.
struct Table<K> {
    entries: Vec<K>,
    indices: HashMap<K, u32>,
}

impl<K> Default for Table<K> {
    fn default() -> Self {
        Table {
            entries: Vec::new(),
            indices: HashMap::new(),
        }
    }
}

impl<K: Hash + Eq + Copy> Table<K> {
    fn index(&mut self, entry: K) -> u32 {
        *self.indices.entry(entry).or_insert_with(|| {
            self.entries.push(entry);
            self.entries.len() as u32 - 1
        })
    }
}

/// A value as a table key: the same bytes are the same value, which is what makes a
/// float hashable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key<'a> {
    String(&'a str),
    Float(u32),
    Double(u64),
    Int(i64),
    Uint(u64),
    Sint(i64),
    Bool(bool),
}

impl<'a> From<&'a Value> for Key<'a> {
    fn from(value: &'a Value) -> Self {
        match value {
            Value::String(s) => Key::String(s),
            Value::Float(f) => Key::Float(f.to_bits()),
            Value::Double(d) => Key::Double(d.to_bits()),
            Value::Int(i) => Key::Int(*i),
            Value::Uint(u) => Key::Uint(*u),
            Value::Sint(s) => Key::Sint(*s),
            Value::Bool(b) => Key::Bool(*b),
        }
    }
}

fn encode_value(key: Key<'_>, out: &mut Vec<u8>) {
    match key {
        Key::String(s) => put_bytes(out, field::STRING, s.as_bytes()),
        Key::Float(bits) => put_f32(out, field::FLOAT, f32::from_bits(bits)),
        Key::Double(bits) => put_f64(out, field::DOUBLE, f64::from_bits(bits)),
        Key::Int(i) => put_u64(out, field::INT, from_i64(i)),
        Key::Uint(u) => put_u64(out, field::UINT, u),
        Key::Sint(s) => put_u64(out, field::SINT, zigzag(s)),
        Key::Bool(b) => put_u64(out, field::BOOL, u64::from(b)),
    }
}

/// A geometry being written as commands, each coordinate relative to the one before.
pub(super) struct Pen<'o> {
    out: &'o mut Vec<u8>,
    cursor: (i32, i32),
}

impl<'o> Pen<'o> {
    pub(super) fn new(out: &'o mut Vec<u8>) -> Self {
        Pen {
            out,
            cursor: (0, 0),
        }
    }

    /// Writes a geometry. A collection has no encoding and is written as nothing.
    pub(super) fn geometry(&mut self, geometry: &Geometry<f64>) {
        match geometry {
            Geometry::Point(point) => self.points(&[point.0]),
            Geometry::MultiPoint(points) => {
                let coords: Vec<Coord<f64>> = points.iter().map(|point| point.0).collect();
                self.points(&coords);
            }
            Geometry::Line(line) => self.line(&[line.start, line.end]),
            Geometry::LineString(line) => self.line(&line.0),
            Geometry::MultiLineString(lines) => {
                for line in lines {
                    self.line(&line.0);
                }
            }
            Geometry::Polygon(polygon) => self.polygon(polygon),
            Geometry::MultiPolygon(polygons) => {
                for polygon in polygons {
                    self.polygon(polygon);
                }
            }
            Geometry::Rect(rect) => self.polygon(&rect.to_polygon()),
            Geometry::Triangle(triangle) => self.polygon(&triangle.to_polygon()),
            Geometry::GeometryCollection(_) => {}
        }
    }

    fn points(&mut self, coords: &[Coord<f64>]) {
        if coords.is_empty() {
            return;
        }
        self.command(MOVE_TO, coords.len());
        for coord in coords {
            self.step(round(*coord));
        }
    }

    fn line(&mut self, coords: &[Coord<f64>]) {
        if coords.is_empty() {
            return;
        }
        self.command(MOVE_TO, 1);
        self.step(round(coords[0]));
        self.command(LINE_TO, coords.len() - 1);
        for coord in &coords[1..] {
            self.step(round(*coord));
        }
    }

    fn polygon(&mut self, polygon: &Polygon<f64>) {
        self.ring(polygon.exterior(), Ring::Outline);
        for hole in polygon.interiors() {
            self.ring(hole, Ring::Hole);
        }
    }

    /// Writes a closed ring, wound for its part, without the closing point the encoding
    /// implies.
    ///
    /// The winding is judged on the rounded coordinates, because it is the only thing that
    /// tells a decoder an outline from a hole and it is the rounded ring the decoder sees.
    /// A thin ring can wind one way at full precision and the other once its vertices land
    /// on the grid; judged before rounding, such an outline would be written unreversed
    /// and read back as a hole, leaving a polygon with holes and no outline at all.
    fn ring(&mut self, ring: &LineString<f64>, part: Ring) {
        let mut coords: Vec<Coord<f64>> = ring.0.iter().map(|coord| rounded(*coord)).collect();
        if coords.len() < 2 {
            return;
        }
        if clockwise(&coords) != matches!(part, Ring::Outline) {
            coords.reverse();
        }
        self.command(MOVE_TO, 1);
        self.step(round(coords[0]));
        self.command(LINE_TO, coords.len() - 2);
        for coord in &coords[1..coords.len() - 1] {
            self.step(round(*coord));
        }
        self.command(CLOSE_PATH, 1);
    }

    fn command(&mut self, id: u64, count: usize) {
        put_varint(self.out, (id & 0x7) | ((count as u64) << 3));
    }

    fn step(&mut self, (x, y): (i32, i32)) {
        // Two points of the grid can lie further apart than an i32 holds; the step wraps, and
        // a decoder adding it up wraps back.
        let (dx, dy) = (x.wrapping_sub(self.cursor.0), y.wrapping_sub(self.cursor.1));
        put_varint(self.out, u64::from(zigzag_i32(dx)));
        put_varint(self.out, u64::from(zigzag_i32(dy)));
        self.cursor = (x, y);
    }
}

/// The part a ring plays in a polygon, which is told by the way it winds.
#[derive(Clone, Copy)]
enum Ring {
    Outline,
    Hole,
}

/// A coordinate on the tile grid.
fn round(coord: Coord<f64>) -> (i32, i32) {
    (coord.x.round() as i32, coord.y.round() as i32)
}

/// A coordinate on the tile grid, still as a coordinate, for the winding to be judged on.
fn rounded(coord: Coord<f64>) -> Coord<f64> {
    Coord {
        x: coord.x.round(),
        y: coord.y.round(),
    }
}

#[cfg(test)]
mod tests {
    use geo::{
        Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon, coord,
        line_string, point, polygon,
    };

    use super::super::wire::Varints;
    use super::*;

    /// The command words a geometry is written as, which is how the specification states
    /// its examples.
    fn commands(geometry: &Geometry<f64>) -> Vec<u64> {
        let mut out = Vec::new();
        Pen::new(&mut out).geometry(geometry);
        Varints::new(&out).collect()
    }

    /// 4.3.5.1: a point at (25, 17).
    #[test]
    fn encodes_a_point() {
        assert_eq!(commands(&point!(x: 25.0, y: 17.0).into()), [9, 50, 34]);
    }

    /// 4.3.5.2: points at (5, 7) and (3, 2).
    #[test]
    fn encodes_a_multipoint() {
        let points = MultiPoint::new(vec![Point::new(5.0, 7.0), Point::new(3.0, 2.0)]);
        assert_eq!(commands(&points.into()), [17, 10, 14, 3, 9]);
    }

    /// 4.3.5.3: a line through (2, 2), (2, 10) and (10, 10).
    #[test]
    fn encodes_a_linestring() {
        let line = line_string![(x: 2.0, y: 2.0), (x: 2.0, y: 10.0), (x: 10.0, y: 10.0)];
        assert_eq!(commands(&line.into()), [9, 4, 4, 18, 0, 16, 16, 0]);
    }

    /// 4.3.5.4: the line above and one from (1, 1) to (3, 5).
    #[test]
    fn encodes_a_multilinestring() {
        let lines = MultiLineString::new(vec![
            line_string![(x: 2.0, y: 2.0), (x: 2.0, y: 10.0), (x: 10.0, y: 10.0)],
            line_string![(x: 1.0, y: 1.0), (x: 3.0, y: 5.0)],
        ]);
        assert_eq!(
            commands(&lines.into()),
            [9, 4, 4, 18, 0, 16, 16, 0, 9, 17, 17, 10, 4, 8]
        );
    }

    /// 4.3.5.5: a polygon through (3, 6), (8, 12) and (20, 34).
    #[test]
    fn encodes_a_polygon() {
        let polygon = polygon![(x: 3.0, y: 6.0), (x: 8.0, y: 12.0), (x: 20.0, y: 34.0)];
        assert_eq!(
            commands(&polygon.into()),
            [9, 6, 12, 18, 10, 12, 24, 44, 15]
        );
    }

    /// 4.3.5.6: two polygons, the second with a hole, where the winding alone tells a
    /// hole from a new polygon.
    #[test]
    fn encodes_a_multipolygon() {
        let square = |lo: f64, hi: f64| {
            LineString::from(vec![(lo, lo), (hi, lo), (hi, hi), (lo, hi), (lo, lo)])
        };
        let polygons = MultiPolygon::new(vec![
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
        ]);
        assert_eq!(
            commands(&polygons.into()),
            [
                9, 0, 0, 26, 20, 0, 0, 20, 19, 0, 15, 9, 22, 2, 26, 18, 0, 0, 18, 17, 0, 15, 9, 4,
                13, 26, 0, 8, 8, 0, 0, 7, 15
            ]
        );
    }

    /// A hole wound the same way as its shell is turned around, and stays a hole rather
    /// than becoming a second copy of the shell.
    #[test]
    fn reverses_a_hole_wound_like_its_shell() {
        let square = |lo: f64, hi: f64| {
            LineString::from(vec![(lo, lo), (hi, lo), (hi, hi), (lo, hi), (lo, lo)])
        };
        let polygon = Polygon::new(square(0.0, 10.0), vec![square(3.0, 7.0)]);
        let tile = Tile {
            layers: vec![Layer {
                name: "t".into(),
                extent: 4096,
                features: vec![Feature {
                    id: Some(1),
                    tags: vec![],
                    geometry: polygon.into(),
                }],
            }],
        };
        let decoded = super::super::decode(&encode(&tile)).unwrap();
        let Geometry::Polygon(polygon) = &decoded.layers[0].features[0].geometry else {
            panic!("not a polygon");
        };
        assert_eq!(polygon.interiors().len(), 1);
        assert_eq!(polygon.interiors()[0].0.len(), 5);
        assert!(
            polygon.interiors()[0]
                .0
                .contains(&coord! { x: 3.0, y: 7.0 })
        );
    }

    /// A ring that pinches against itself once rounded is still written as an outline.
    ///
    /// These are the coordinates of a shading polygon traced from real elevation, against
    /// the right edge of its tile. Two of its vertices round onto the same point, which
    /// leaves a ring that touches itself; a geometric winding test has no defined answer
    /// there, but the area the specification measures is defined either way.
    #[test]
    fn writes_a_ring_that_pinches_when_rounded_as_an_outline() {
        let polygon = polygon![
            (x: 4_093.575_040_353_221, y: 4064.0),
            (x: 4_094.210_861_254_807_2, y: 4080.0),
            (x: 4_095.829_430_867_713, y: 4_096.0),
            (x: 4_096.0, y: 4_100.951_370_608_815_5),
            (x: 4_096.103_825_384_771, y: 4_096.0),
            (x: 4_097.534_488_497_868, y: 4080.0),
            (x: 4_100.504_089_085_348, y: 4064.0),
            (x: 4_096.0, y: 4_049.676_732_345_631_5),
        ];
        let tile = Tile {
            layers: vec![Layer {
                name: "t".into(),
                extent: 4096,
                features: vec![Feature {
                    id: None,
                    tags: vec![],
                    geometry: polygon.into(),
                }],
            }],
        };
        let decoded = super::super::decode(&encode(&tile)).unwrap();
        let Geometry::Polygon(polygon) = &decoded.layers[0].features[0].geometry else {
            panic!("not a polygon");
        };
        assert!(polygon.interiors().is_empty());
    }

    #[test]
    fn shares_keys_and_values_within_a_layer() {
        let feature = |tags: Vec<(&str, Value)>| Feature {
            id: None,
            tags: tags.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            geometry: point!(x: 1.0, y: 1.0).into(),
        };
        let layer = Layer {
            name: "l".into(),
            extent: 4096,
            features: vec![
                feature(vec![("a", Value::from("x")), ("b", Value::Int(1))]),
                feature(vec![("a", Value::from("x")), ("b", Value::Int(2))]),
                feature(vec![("a", Value::Double(1.0)), ("c", Value::Bool(true))]),
            ],
        };
        let bytes = encode(&Tile {
            layers: vec![layer],
        });
        let layer = super::super::TileRef::new(&bytes)
            .layers()
            .next()
            .unwrap()
            .unwrap();
        assert_eq!(layer.keys, ["a", "b", "c"]);
        assert_eq!(layer.values.len(), 5);
    }

    /// A step between two points can be wider than either, which the format wraps: the
    /// decoder adds steps up the same way.
    #[test]
    fn a_step_across_the_whole_grid_wraps() {
        let line = line_string![
            (x: f64::from(i32::MIN), y: 0.0),
            (x: f64::from(i32::MAX), y: 0.0),
        ];
        // The second step is 2^32 - 1, which is -1.
        assert_eq!(commands(&line.into())[3..], [10, 1, 0]);
    }
}
