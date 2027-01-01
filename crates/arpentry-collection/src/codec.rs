//! The bytes of a stored feature.
//!
//! A record is laid out so that what is read most is read first and cheapest:
//!
//! ```text
//! id: u64 le | zooms: u8 u8 | kind: u8 | tags length: varint | tags | geometry
//! ```
//!
//! The identifier, the zooms and the kind are at fixed offsets. The tags come next with
//! their length in front, so a filter reads them without looking at the geometry and the
//! geometry is found without walking the tags. Each tag is a key, as its position in the
//! collection's sorted list of keys, and a value inline: a type byte, then a varint length
//! and the bytes of a string, a zigzag varint for an integer, eight bytes for a float, and
//! nothing more for a boolean.
//!
//! A geometry is its coordinates on the grid, each the zigzag varint of its step from the
//! one before, starting from the origin and running on across rings and parts. Counts go in
//! front of every sequence. A ring is stored without the position that closes it.
//!
//! Decoding never panics and never trusts a count: bytes that are cut short or were never
//! a record read as less -- fewer tags, fewer positions -- rather than as an error, because
//! a collection that opened is read without failing.

use arpentry_index::Entry;
use geo::{Coord, Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon};

use crate::feature::{ValueRef, Zooms};
use crate::grid::{from_grid, to_grid};

const STRING: u8 = 0;
const INTEGER: u8 = 1;
const FLOAT: u8 = 2;
const FALSE: u8 = 3;
const TRUE: u8 = 4;

/// Where the tags length starts: after the identifier, the zooms and the kind.
const FIXED_BYTES: usize = 11;

/// The kinds of geometry a record holds, and the code each is stored as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Point = 1,
    LineString = 2,
    Polygon = 3,
    MultiPoint = 4,
    MultiLineString = 5,
    MultiPolygon = 6,
}

impl Kind {
    pub(crate) const ALL: [Kind; 6] = [
        Kind::Point,
        Kind::LineString,
        Kind::Polygon,
        Kind::MultiPoint,
        Kind::MultiLineString,
        Kind::MultiPolygon,
    ];

    fn from_code(code: u8) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| *kind as u8 == code)
    }

    /// The name GeoJSON and the style specification give the kind.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Point => "Point",
            Kind::LineString => "LineString",
            Kind::Polygon => "Polygon",
            Kind::MultiPoint => "MultiPoint",
            Kind::MultiLineString => "MultiLineString",
            Kind::MultiPolygon => "MultiPolygon",
        }
    }
}

type Cell = [i32; 2];

/// A geometry snapped to the grid, cleaned of what the snapping made meaningless: a step
/// that goes nowhere, a line of one position, a ring of fewer than three.
pub(crate) enum Shape {
    Point(Cell),
    LineString(Vec<Cell>),
    Polygon(Vec<Vec<Cell>>),
    MultiPoint(Vec<Cell>),
    MultiLineString(Vec<Vec<Cell>>),
    MultiPolygon(Vec<Vec<Vec<Cell>>>),
}

/// What snapping a geometry to the grid gives.
pub(crate) enum Snapped {
    Shape(Shape),
    /// Nothing is left, or nothing was there: a feature with no coordinates meets no area.
    Empty,
    /// A collection of geometries, which a record cannot hold.
    Collection,
}

impl Shape {
    /// Snaps a geometry to the grid.
    pub(crate) fn snap(geometry: &Geometry<f64>) -> Snapped {
        let shape = match geometry {
            Geometry::Point(point) => Some(Shape::Point(cell(point.0))),
            Geometry::MultiPoint(points) => {
                let cells: Vec<Cell> = points.iter().map(|point| cell(point.0)).collect();
                (!cells.is_empty()).then_some(Shape::MultiPoint(cells))
            }
            Geometry::Line(line) => line_of(&LineString::from(*line)).map(Shape::LineString),
            Geometry::LineString(line) => line_of(line).map(Shape::LineString),
            Geometry::MultiLineString(lines) => {
                let lines: Vec<Vec<Cell>> = lines.iter().filter_map(line_of).collect();
                (!lines.is_empty()).then_some(Shape::MultiLineString(lines))
            }
            Geometry::Polygon(polygon) => polygon_of(polygon).map(Shape::Polygon),
            Geometry::Rect(rect) => polygon_of(&rect.to_polygon()).map(Shape::Polygon),
            Geometry::Triangle(triangle) => polygon_of(&triangle.to_polygon()).map(Shape::Polygon),
            Geometry::MultiPolygon(polygons) => {
                let polygons: Vec<Vec<Vec<Cell>>> =
                    polygons.iter().filter_map(polygon_of).collect();
                (!polygons.is_empty()).then_some(Shape::MultiPolygon(polygons))
            }
            Geometry::GeometryCollection(_) => return Snapped::Collection,
        };
        shape.map_or(Snapped::Empty, Snapped::Shape)
    }

    pub(crate) fn kind(&self) -> Kind {
        match self {
            Shape::Point(_) => Kind::Point,
            Shape::LineString(_) => Kind::LineString,
            Shape::Polygon(_) => Kind::Polygon,
            Shape::MultiPoint(_) => Kind::MultiPoint,
            Shape::MultiLineString(_) => Kind::MultiLineString,
            Shape::MultiPolygon(_) => Kind::MultiPolygon,
        }
    }

    /// The smallest grid box holding every position, with the zooms given.
    pub(crate) fn envelope(&self, zooms: Zooms) -> Entry {
        let mut min = [i32::MAX; 2];
        let mut max = [i32::MIN; 2];
        self.visit(&mut |cell| {
            min = [min[0].min(cell[0]), min[1].min(cell[1])];
            max = [max[0].max(cell[0]), max[1].max(cell[1])];
        });
        Entry::new(min, max, zooms.min()..zooms.end())
    }

    fn visit(&self, visit: &mut impl FnMut(Cell)) {
        let mut line = |cells: &[Cell]| cells.iter().copied().for_each(&mut *visit);
        match self {
            Shape::Point(cell) => line(std::slice::from_ref(cell)),
            Shape::LineString(cells) | Shape::MultiPoint(cells) => line(cells),
            Shape::Polygon(rings) | Shape::MultiLineString(rings) => {
                for ring in rings {
                    line(ring);
                }
            }
            Shape::MultiPolygon(polygons) => {
                for ring in polygons.iter().flatten() {
                    line(ring);
                }
            }
        }
    }

    /// Appends the geometry's bytes.
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        let mut pen = Pen { out, at: [0, 0] };
        match self {
            Shape::Point(cell) => pen.step(*cell),
            Shape::LineString(cells) | Shape::MultiPoint(cells) => pen.sequence(cells),
            Shape::Polygon(rings) | Shape::MultiLineString(rings) => pen.sequences(rings),
            Shape::MultiPolygon(polygons) => {
                put_varint(pen.out, polygons.len() as u64);
                for rings in polygons {
                    pen.sequences(rings);
                }
            }
        }
    }
}

fn cell(coord: Coord<f64>) -> Cell {
    [to_grid(coord.x), to_grid(coord.y)]
}

/// The cells of a line, with the steps that go nowhere taken out; `None` below two.
fn line_of(line: &LineString<f64>) -> Option<Vec<Cell>> {
    let cells = distinct(line);
    (cells.len() >= 2).then_some(cells)
}

/// The rings of a polygon without their closing positions; `None` when the outline does
/// not keep three positions. A hole that does not is dropped.
fn polygon_of(polygon: &Polygon<f64>) -> Option<Vec<Vec<Cell>>> {
    let exterior = ring_of(polygon.exterior())?;
    let mut rings = vec![exterior];
    rings.extend(polygon.interiors().iter().filter_map(ring_of));
    Some(rings)
}

fn ring_of(ring: &LineString<f64>) -> Option<Vec<Cell>> {
    let mut cells = distinct(ring);
    if cells.len() > 1 && cells.first() == cells.last() {
        cells.pop();
    }
    (cells.len() >= 3).then_some(cells)
}

fn distinct(line: &LineString<f64>) -> Vec<Cell> {
    let mut cells: Vec<Cell> = Vec::with_capacity(line.0.len());
    for coord in &line.0 {
        let next = cell(*coord);
        if cells.last() != Some(&next) {
            cells.push(next);
        }
    }
    cells
}

/// Writes positions as steps from the one before.
struct Pen<'o> {
    out: &'o mut Vec<u8>,
    at: Cell,
}

impl Pen<'_> {
    fn step(&mut self, cell: Cell) {
        put_varint(self.out, zigzag(i64::from(cell[0]) - i64::from(self.at[0])));
        put_varint(self.out, zigzag(i64::from(cell[1]) - i64::from(self.at[1])));
        self.at = cell;
    }

    fn sequence(&mut self, cells: &[Cell]) {
        put_varint(self.out, cells.len() as u64);
        for cell in cells {
            self.step(*cell);
        }
    }

    fn sequences(&mut self, sequences: &[Vec<Cell>]) {
        put_varint(self.out, sequences.len() as u64);
        for cells in sequences {
            self.sequence(cells);
        }
    }
}

/// A value stored in a record, borrowed from it.
pub(crate) fn encode_value(value: ValueRef<'_>, out: &mut Vec<u8>) {
    match value {
        ValueRef::String(string) => {
            out.push(STRING);
            put_varint(out, string.len() as u64);
            out.extend_from_slice(string.as_bytes());
        }
        ValueRef::Integer(integer) => {
            out.push(INTEGER);
            put_varint(out, zigzag(integer));
        }
        ValueRef::Float(float) => {
            out.push(FLOAT);
            out.extend_from_slice(&float.to_le_bytes());
        }
        ValueRef::Bool(false) => out.push(FALSE),
        ValueRef::Bool(true) => out.push(TRUE),
    }
}

/// Appends a record: the fixed part, the tags as keys already numbered, and the geometry.
pub(crate) fn encode_record<'v>(
    id: u64,
    zooms: Zooms,
    shape: &Shape,
    tags: impl Iterator<Item = (u32, ValueRef<'v>)>,
    scratch: &mut Vec<u8>,
    out: &mut Vec<u8>,
) {
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&[zooms.min(), zooms.end(), shape.kind() as u8]);
    scratch.clear();
    for (key, value) in tags {
        put_varint(scratch, u64::from(key));
        encode_value(value, scratch);
    }
    put_varint(out, scratch.len() as u64);
    out.extend_from_slice(scratch);
    shape.encode(out);
}

/// Appends a copy of a record with its keys renumbered by `keys`, which maps the number a
/// key was written with to the number it has now.
pub(crate) fn renumber(record: &[u8], keys: &[u32], scratch: &mut Vec<u8>, out: &mut Vec<u8>) {
    let parsed = Record::parse(record);
    out.extend_from_slice(&record[..FIXED_BYTES.min(record.len())]);
    // The keys are numbered in sorted order, so sorting by number stores every feature's
    // tags sorted by key: the same tags are the same bytes whatever order they were given.
    let mut tags: Vec<(u32, ValueRef<'_>)> = parsed
        .tags()
        .map(|(key, value)| (keys.get(key as usize).copied().unwrap_or(key), value))
        .collect();
    tags.sort_by_key(|(key, _)| *key);
    scratch.clear();
    for (key, value) in tags {
        put_varint(scratch, u64::from(key));
        encode_value(value, scratch);
    }
    put_varint(out, scratch.len() as u64);
    out.extend_from_slice(scratch);
    out.extend_from_slice(parsed.geometry);
}

/// A record, read in place.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Record<'a> {
    pub(crate) id: u64,
    pub(crate) zooms: Zooms,
    pub(crate) kind: Option<Kind>,
    tags: &'a [u8],
    geometry: &'a [u8],
}

impl<'a> Record<'a> {
    pub(crate) fn parse(bytes: &'a [u8]) -> Record<'a> {
        let mut cursor = Cursor::new(bytes);
        let id = cursor
            .take(8)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(0, u64::from_le_bytes);
        let fixed = cursor.take(3).unwrap_or(&[0, 0, 0]);
        let zooms = Zooms::new(fixed[0], fixed[1].max(fixed[0])).unwrap_or(Zooms::ALL);
        let kind = Kind::from_code(fixed[2]);
        let tags_length = cursor.varint().unwrap_or(0);
        let tags = usize::try_from(tags_length)
            .ok()
            .and_then(|length| cursor.take(length))
            .unwrap_or_default();
        Record {
            id,
            zooms,
            kind,
            tags,
            geometry: cursor.rest(),
        }
    }

    /// The tags, as the number of their key and their value.
    pub(crate) fn tags(&self) -> Tags<'a> {
        Tags {
            cursor: Cursor::new(self.tags),
        }
    }

    /// The geometry in metres, or an empty collection when the record holds none.
    pub(crate) fn geometry(&self) -> Geometry<f64> {
        let mut reader = Reader {
            cursor: Cursor::new(self.geometry),
            at: [0, 0],
        };
        match self.kind {
            Some(Kind::Point) => Point::from(reader.step()).into(),
            Some(Kind::LineString) => LineString::new(reader.sequence()).into(),
            Some(Kind::Polygon) => reader.polygon().into(),
            Some(Kind::MultiPoint) => {
                MultiPoint::new(reader.sequence().into_iter().map(Point::from).collect()).into()
            }
            Some(Kind::MultiLineString) => MultiLineString::new(
                reader
                    .sequences()
                    .into_iter()
                    .map(LineString::new)
                    .collect(),
            )
            .into(),
            Some(Kind::MultiPolygon) => {
                let count = reader.count();
                MultiPolygon::new((0..count).map(|_| reader.polygon()).collect()).into()
            }
            None => Geometry::GeometryCollection(geo::GeometryCollection::default()),
        }
    }
}

/// The tags of a record, as the number of their key and their value.
#[derive(Clone, Debug)]
pub(crate) struct Tags<'a> {
    cursor: Cursor<'a>,
}

impl<'a> Tags<'a> {
    /// The value of the tag with this key number, or `None` when the record has no such
    /// tag.
    ///
    /// The tags before it are stepped over, not decoded: a string is checked to be UTF-8
    /// only when it is the one asked for. A feature is asked for a few of its tags by every
    /// filter of every tile it meets, so this is what a lookup costs.
    pub(crate) fn value_of(mut self, wanted: u32) -> Option<ValueRef<'a>> {
        loop {
            let key = u32::try_from(self.cursor.varint()?).ok()?;
            if key == wanted {
                return self.value();
            }
            self.skip_value()?;
        }
    }

    fn value(&mut self) -> Option<ValueRef<'a>> {
        Some(match self.cursor.byte()? {
            STRING => {
                let length = usize::try_from(self.cursor.varint()?).ok()?;
                // A string that is not UTF-8 was not written here; it reads as empty rather
                // than as an error.
                ValueRef::String(std::str::from_utf8(self.cursor.take(length)?).unwrap_or(""))
            }
            INTEGER => ValueRef::Integer(unzigzag(self.cursor.varint()?)),
            FLOAT => ValueRef::Float(f64::from_le_bytes(self.cursor.take(8)?.try_into().ok()?)),
            FALSE => ValueRef::Bool(false),
            TRUE => ValueRef::Bool(true),
            _ => return None,
        })
    }

    fn skip_value(&mut self) -> Option<()> {
        match self.cursor.byte()? {
            STRING => {
                let length = usize::try_from(self.cursor.varint()?).ok()?;
                self.cursor.take(length)?;
            }
            INTEGER => {
                self.cursor.varint()?;
            }
            FLOAT => {
                self.cursor.take(8)?;
            }
            FALSE | TRUE => {}
            _ => return None,
        }
        Some(())
    }
}

impl<'a> Iterator for Tags<'a> {
    type Item = (u32, ValueRef<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = u32::try_from(self.cursor.varint()?).ok()?;
        Some((key, self.value()?))
    }
}

/// Reads positions as steps from the one before.
struct Reader<'a> {
    cursor: Cursor<'a>,
    at: Cell,
}

impl Reader<'_> {
    /// A count, never more than the bytes left could hold, so that a damaged count cannot
    /// ask for a vast allocation.
    fn count(&mut self) -> usize {
        let count = self.cursor.varint().unwrap_or(0);
        usize::try_from(count)
            .unwrap_or(usize::MAX)
            .min(self.cursor.remaining())
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "a step between two i32 lands on an i32; the addition wraps a damaged one"
    )]
    fn step(&mut self) -> Coord<f64> {
        let dx = unzigzag(self.cursor.varint().unwrap_or(0));
        let dy = unzigzag(self.cursor.varint().unwrap_or(0));
        self.at = [
            (i64::from(self.at[0]) + dx) as i32,
            (i64::from(self.at[1]) + dy) as i32,
        ];
        Coord {
            x: from_grid(self.at[0]),
            y: from_grid(self.at[1]),
        }
    }

    fn sequence(&mut self) -> Vec<Coord<f64>> {
        let count = self.count();
        (0..count).map(|_| self.step()).collect()
    }

    fn sequences(&mut self) -> Vec<Vec<Coord<f64>>> {
        let count = self.count();
        (0..count).map(|_| self.sequence()).collect()
    }

    /// A polygon, its rings closed again.
    fn polygon(&mut self) -> Polygon<f64> {
        let mut rings = self.sequences().into_iter().map(|mut ring| {
            if let Some(first) = ring.first().copied() {
                ring.push(first);
            }
            LineString::new(ring)
        });
        let exterior = rings.next().unwrap_or_else(|| LineString::new(Vec::new()));
        Polygon::new(exterior, rings.collect())
    }
}

/// A position in a slice of bytes that is read forward and never past its end.
#[derive(Clone, Debug)]
struct Cursor<'a> {
    bytes: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    fn remaining(&self) -> usize {
        self.bytes.len()
    }

    fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    fn byte(&mut self) -> Option<u8> {
        let (&first, rest) = self.bytes.split_first()?;
        self.bytes = rest;
        Some(first)
    }

    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        if length > self.bytes.len() {
            return None;
        }
        let (taken, rest) = self.bytes.split_at(length);
        self.bytes = rest;
        Some(taken)
    }

    fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
}

/// Writes seven bits per byte, low group first, with the high bit set while more follow.
#[expect(
    clippy::cast_possible_truncation,
    reason = "seven bits at a time, and the loop shifts away what it has written"
)]
pub(crate) fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

/// Maps a signed step onto an unsigned one that is small when the step is small.
#[expect(
    clippy::cast_sign_loss,
    reason = "zigzag reinterprets the bits; unzigzag reverses it"
)]
fn zigzag(value: i64) -> u64 {
    ((value << 1) ^ (value >> 63)) as u64
}

#[expect(
    clippy::cast_possible_wrap,
    reason = "the inverse of zigzag, over the same bits"
)]
fn unzigzag(value: u64) -> i64 {
    ((value >> 1) as i64) ^ -((value & 1) as i64)
}

#[cfg(test)]
mod tests {
    use geo::{line_string, point, polygon};

    use super::*;

    fn round_trip(geometry: &Geometry<f64>) -> Geometry<f64> {
        let Snapped::Shape(shape) = Shape::snap(geometry) else {
            panic!("not a shape")
        };
        let mut bytes = Vec::new();
        encode_record(
            7,
            Zooms::ALL,
            &shape,
            std::iter::empty(),
            &mut Vec::new(),
            &mut bytes,
        );
        Record::parse(&bytes).geometry()
    }

    #[test]
    fn a_geometry_on_the_grid_reads_back_as_it_was() {
        let g = crate::GRID;
        let square: Geometry<f64> = polygon![
            (x: 0.0, y: 0.0), (x: 100.0 * g, y: 0.0), (x: 100.0 * g, y: 100.0 * g), (x: 0.0, y: 100.0 * g)
        ]
        .into();
        assert_eq!(round_trip(&square), square);
        let line: Geometry<f64> =
            line_string![(x: -5.0 * g, y: 3.0 * g), (x: 7.0 * g, y: -9.0 * g)].into();
        assert_eq!(round_trip(&line), line);
        let point: Geometry<f64> = point!(x: 1e6 * g, y: -1e6 * g).into();
        assert_eq!(round_trip(&point), point);
    }

    #[test]
    fn snapping_drops_what_it_makes_meaningless() {
        let tiny = crate::GRID / 10.0;
        let collapsed: Geometry<f64> = line_string![(x: 0.0, y: 0.0), (x: tiny, y: tiny)].into();
        assert!(matches!(Shape::snap(&collapsed), Snapped::Empty));
        let sliver: Geometry<f64> =
            polygon![(x: 0.0, y: 0.0), (x: tiny, y: 0.0), (x: tiny, y: tiny)].into();
        assert!(matches!(Shape::snap(&sliver), Snapped::Empty));
        let nothing: Geometry<f64> = MultiPolygon::<f64>::new(Vec::new()).into();
        assert!(matches!(Shape::snap(&nothing), Snapped::Empty));
    }

    #[test]
    fn tags_and_the_fixed_part_read_back() {
        let Snapped::Shape(shape) = Shape::snap(&point!(x: 0.0, y: 0.0).into()) else {
            panic!()
        };
        let tags = [
            (0, ValueRef::String("résidentiel")),
            (3, ValueRef::Integer(-42)),
            (1, ValueRef::Float(0.5)),
            (2, ValueRef::Bool(true)),
        ];
        let mut bytes = Vec::new();
        encode_record(
            u64::MAX,
            Zooms::new(9, 10).unwrap(),
            &shape,
            tags.into_iter(),
            &mut Vec::new(),
            &mut bytes,
        );
        let record = Record::parse(&bytes);
        assert_eq!(record.id, u64::MAX);
        assert_eq!(record.zooms, Zooms::new(9, 10).unwrap());
        assert_eq!(record.tags().collect::<Vec<_>>(), tags);

        let mut renumbered = Vec::new();
        renumber(&bytes, &[5, 6, 7, 8], &mut Vec::new(), &mut renumbered);
        let keys: Vec<u32> = Record::parse(&renumbered).tags().map(|(k, _)| k).collect();
        assert_eq!(keys, [5, 6, 7, 8], "renumbered, and stored sorted by key");
    }

    #[test]
    fn damaged_bytes_read_as_less_and_never_panic() {
        let Snapped::Shape(shape) =
            Shape::snap(&polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0)].into())
        else {
            panic!()
        };
        let mut bytes = Vec::new();
        encode_record(
            1,
            Zooms::ALL,
            &shape,
            [(0, ValueRef::String("x"))].into_iter(),
            &mut Vec::new(),
            &mut bytes,
        );
        for end in 0..bytes.len() {
            let record = Record::parse(&bytes[..end]);
            let _ = record.tags().count();
            let _ = record.geometry();
        }
        let garbage = [0xffu8; 64];
        let record = Record::parse(&garbage);
        let _ = record.tags().count();
        let _ = record.geometry();
    }
}
