//! The `.shp` file: the geometries, decoded in the order the file stores them.
//!
//! The records are read one after the other rather than sought through the `.shx` index:
//! that index is optional in the specification, and a file that lacks one is not otherwise
//! different. The length a record declares for itself is what moves the cursor to the next
//! one, so a geometry this module decodes only in part, or does not decode at all, still
//! leaves the records that follow it readable.

use arpentry_io::ReadAt;
use geo::{
    Coord, Geometry, LineString, MultiLineString, MultiPoint, MultiPolygon, Point, Polygon, Rect,
};

use crate::cursor::Cursor;
use crate::error::{Error, Part, Result};

/// The header of the file, whose fixed size is what the first record is offset by.
const HEADER_SIZE: usize = 100;

/// The value the specification gives to the first field of the header.
const FILE_CODE: i32 = 9994;

/// A record number and a content length, four bytes each, precede the content of a record.
const RECORD_HEADER_SIZE: usize = 8;

/// The geometry types of the specification, by the value the file stores for them.
///
/// The Z and M variants of a type share the layout of their plain counterpart and append
/// their extra ordinates after it, which is why the reader decodes them as their
/// two-dimensional projection instead of rejecting them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeType {
    /// A feature whose attributes are known and whose geometry is not.
    Null = 0,
    Point = 1,
    Polyline = 3,
    Polygon = 5,
    MultiPoint = 8,
    PointZ = 11,
    PolylineZ = 13,
    PolygonZ = 15,
    MultiPointZ = 18,
    PointM = 21,
    PolylineM = 23,
    PolygonM = 25,
    MultiPointM = 28,
    /// A mesh of triangle strips and fans, which the reader does not decode.
    MultiPatch = 31,
}

impl ShapeType {
    /// The value the file stores for the type.
    #[must_use]
    pub fn code(self) -> i32 {
        self as i32
    }

    /// The type a stored value stands for, if any.
    #[must_use]
    pub fn from_code(code: i32) -> Option<Self> {
        Some(match code {
            0 => ShapeType::Null,
            1 => ShapeType::Point,
            3 => ShapeType::Polyline,
            5 => ShapeType::Polygon,
            8 => ShapeType::MultiPoint,
            11 => ShapeType::PointZ,
            13 => ShapeType::PolylineZ,
            15 => ShapeType::PolygonZ,
            18 => ShapeType::MultiPointZ,
            21 => ShapeType::PointM,
            23 => ShapeType::PolylineM,
            25 => ShapeType::PolygonM,
            28 => ShapeType::MultiPointM,
            31 => ShapeType::MultiPatch,
            _ => return None,
        })
    }
}

/// The header of a shapefile, which describes the whole of its content.
#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    /// The type of every geometry in the file, save the null shapes among them.
    pub shape_type: ShapeType,
    /// The bounds of the geometries, which the file states rather than computes and which
    /// are therefore only as accurate as the writer made them.
    pub bounds: Rect<f64>,
    /// The lowest and highest Z ordinate, both zero when the geometries carry none.
    pub z_range: [f64; 2],
    /// The lowest and highest measure, both zero when the geometries carry none.
    pub m_range: [f64; 2],
}

/// The geometries of a `.shp` file, one record after another.
#[derive(Debug)]
pub(crate) struct Geometries<S> {
    cursor: Cursor<S>,
    header: Header,
    /// The offset the last record ends at, past which the file holds nothing to read.
    end: u64,
}

impl<S: ReadAt> Geometries<S> {
    pub(crate) fn new(source: S) -> Result<Self> {
        let len = source.len()?;
        if len < HEADER_SIZE as u64 {
            return Err(Error::NotAShapefile);
        }
        let mut cursor = Cursor::new(source, 0);
        let mut head = Bytes(cursor.take(HEADER_SIZE)?);
        let malformed = |Underflow| Error::malformed(Part::Shapes, "the header is short");
        if head.i32_be().map_err(malformed)? != FILE_CODE {
            return Err(Error::NotAShapefile);
        }
        let header = (|| -> std::result::Result<(Header, u64), Underflow> {
            head.skip(20)?;
            // The header states the length of the whole file in 16 bit words. A writer that
            // interrupted itself leaves behind a length longer than the file, so the file
            // itself has the final say.
            let declared = u64::try_from(head.i32_be()?).unwrap_or(0) * 2;
            let end = if declared > HEADER_SIZE as u64 {
                declared.min(len)
            } else {
                len
            };
            head.skip(4)?;
            let code = head.i32_le()?;
            let shape_type = ShapeType::from_code(code).ok_or(Underflow)?;
            let min = Coord {
                x: head.f64_le()?,
                y: head.f64_le()?,
            };
            let max = Coord {
                x: head.f64_le()?,
                y: head.f64_le()?,
            };
            let z_range = [head.f64_le()?, head.f64_le()?];
            let m_range = [head.f64_le()?, head.f64_le()?];
            Ok((
                Header {
                    shape_type,
                    bounds: Rect::new(min, max),
                    z_range,
                    m_range,
                },
                end,
            ))
        })();
        let (header, end) =
            header.map_err(|Underflow| Error::malformed(Part::Shapes, "unknown shape type"))?;
        Ok(Self {
            cursor,
            header,
            end,
        })
    }

    pub(crate) fn header(&self) -> &Header {
        &self.header
    }

    /// Decodes the next record as its number and its geometry, or returns `None` once the
    /// file holds no further record. A record of the null shape type decodes to no geometry:
    /// the specification uses it for a feature whose attributes are known and whose geometry
    /// is not.
    pub(crate) fn next(&mut self) -> Result<Option<(u32, Option<Geometry<f64>>)>> {
        if self.cursor.position() + RECORD_HEADER_SIZE as u64 > self.end {
            return Ok(None);
        }
        let mut head = Bytes(self.cursor.take(RECORD_HEADER_SIZE)?);
        let number = u32::try_from(head.i32_be().unwrap_or(0)).unwrap_or(0);
        let length = i64::from(head.i32_be().unwrap_or(0)) * 2;
        let content = self.cursor.position();
        let Some(length) = usize::try_from(length)
            .ok()
            .filter(|&length| length >= 4 && content + length as u64 <= self.end)
        else {
            return Err(Error::malformed(
                Part::Shapes,
                format!(
                    "record {number} declares {length} bytes of content, which the file does not hold"
                ),
            ));
        };
        let bytes = self.cursor.take(length)?;
        decode(number, bytes).map(|geometry| Some((number, geometry)))
    }
}

/// The geometry of a record, from its content.
fn decode(number: u32, content: &[u8]) -> Result<Option<Geometry<f64>>> {
    let mut bytes = Bytes(content);
    let malformed =
        |Underflow| Error::malformed(Part::Shapes, format!("record {number} is malformed"));
    let code = bytes.i32_le().map_err(malformed)?;
    let shape_type = ShapeType::from_code(code).ok_or_else(|| {
        Error::malformed(
            Part::Shapes,
            format!("record {number} has the unknown shape type {code}"),
        )
    })?;
    let geometry = match shape_type {
        ShapeType::Null => return Ok(None),
        ShapeType::Point | ShapeType::PointZ | ShapeType::PointM => point(&mut bytes),
        ShapeType::MultiPoint | ShapeType::MultiPointZ | ShapeType::MultiPointM => {
            multi_point(&mut bytes)
        }
        ShapeType::Polyline | ShapeType::PolylineZ | ShapeType::PolylineM => polyline(&mut bytes),
        ShapeType::Polygon | ShapeType::PolygonZ | ShapeType::PolygonM => polygon(&mut bytes),
        ShapeType::MultiPatch => return Err(Error::Multipatch { record: number }),
    };
    geometry.map(Some).map_err(malformed)
}

fn point(bytes: &mut Bytes<'_>) -> std::result::Result<Geometry<f64>, Underflow> {
    let x = bytes.f64_le()?;
    let y = bytes.f64_le()?;
    Ok(Point::new(x, y).into())
}

fn multi_point(bytes: &mut Bytes<'_>) -> std::result::Result<Geometry<f64>, Underflow> {
    skip_envelope(bytes)?;
    let count = bytes.i32_le()?;
    let points = coordinates(bytes, count)?.into_iter().map(Point::from);
    Ok(MultiPoint::new(points.collect()).into())
}

fn polyline(bytes: &mut Bytes<'_>) -> std::result::Result<Geometry<f64>, Underflow> {
    let mut lines: Vec<LineString<f64>> = parts(bytes)?.into_iter().map(LineString::new).collect();
    // The parts of a polyline are disjoint, so joining them would invent segments the file
    // does not contain.
    Ok(if lines.len() == 1 {
        lines.pop().expect("one line").into()
    } else {
        MultiLineString::new(lines).into()
    })
}

fn polygon(bytes: &mut Bytes<'_>) -> std::result::Result<Geometry<f64>, Underflow> {
    // The specification orders the vertices of an outer ring clockwise and those of a hole
    // counter-clockwise, but it does not record which outer ring a hole belongs to.
    let mut shells = Vec::new();
    let mut holes = Vec::new();
    for part in parts(bytes)? {
        if part.len() < 4 || part.first() != part.last() {
            return Err(Underflow);
        }
        let ring = LineString::new(part);
        if signed_area(&ring) > 0.0 {
            holes.push(ring);
        } else {
            shells.push(ring);
        }
    }
    if shells.is_empty() {
        // Writers that disregard the ordering rule emit every ring counter-clockwise. Reading
        // those rings as holes of nothing would drop the geometry, so read them as outer rings
        // instead.
        shells = std::mem::take(&mut holes);
    }

    let mut shells: Vec<Shell> = shells.into_iter().map(Shell::new).collect();
    let mut interiors: Vec<Vec<LineString<f64>>> = vec![Vec::new(); shells.len()];
    for hole in holes {
        if let Some(owner) = enclosing_shell(&shells, &hole) {
            interiors[owner].push(hole);
        } else {
            // A hole no ring encloses cannot be subtracted from anything. Reading it as an
            // outer ring keeps the area the file describes instead of discarding it.
            shells.push(Shell::new(hole));
            interiors.push(Vec::new());
        }
    }
    let mut polygons: Vec<Polygon<f64>> = shells
        .into_iter()
        .zip(interiors)
        .map(|(shell, holes)| Polygon::new(shell.ring, holes))
        .collect();
    Ok(if polygons.len() == 1 {
        polygons.pop().expect("one polygon").into()
    } else {
        MultiPolygon::new(polygons).into()
    })
}

/// The index of the smallest shell enclosing the first vertex of `hole`, or `None` if none
/// does. The smallest one owns the hole because a ring may itself sit inside a hole of a
/// larger ring, and the hole then belongs to the inner ring rather than to the outer one.
fn enclosing_shell(shells: &[Shell], hole: &LineString<f64>) -> Option<usize> {
    let vertex = hole.0[0];
    shells
        .iter()
        .enumerate()
        .filter(|(_, shell)| shell.encloses(vertex))
        .min_by(|(_, a), (_, b)| a.area.total_cmp(&b.area))
        .map(|(index, _)| index)
}

/// How many edges of a shell a band holds on average: enough that a query's band is a
/// few cache lines, few enough that the ray cast reads a sliver of a large ring.
///
/// Also how many bands an edge crosses on average, at most. A ring whose edges each run its
/// whole height would otherwise be held once per band by every one of them, which is the
/// square of its vertices.
const EDGES_PER_BAND: usize = 16;

/// An outer ring, with what giving it its holes asks over and over: its area, and its
/// edges bucketed by height, so that the ray cast of a point-in-ring test visits the edges
/// at the point's height rather than the whole ring. A coastline cell holds thousands of
/// islands inside a shell of a hundred thousand vertices, which is where the whole ring
/// per hole is what a read costs.
struct Shell {
    ring: LineString<f64>,
    /// Twice the area, unsigned, which is all that comparing two shells needs.
    area: f64,
    min_y: f64,
    max_y: f64,
    /// The height of one band.
    band: f64,
    /// The edges of the ring, by the index of their first vertex, in every band their
    /// span meets.
    bands: Vec<Vec<usize>>,
}

impl Shell {
    fn new(ring: LineString<f64>) -> Self {
        let area = signed_area(&ring).abs();
        let (min_y, max_y) = ring
            .0
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(min, max), coord| {
                (min.min(coord.y), max.max(coord.y))
            });
        let height = max_y - min_y;
        let climb: f64 = ring.0.windows(2).map(|p| (p[1].y - p[0].y).abs()).sum();
        let edges = ring.0.len() - 1;
        // Cut into `count` bands, the edges cross `count * climb / height` of them in all.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_precision_loss,
            clippy::cast_sign_loss,
            reason = "counts far below 2^52, and one that is not a number is no band"
        )]
        let crossed = ((edges * EDGES_PER_BAND) as f64 * height / climb) as usize;
        let count = (edges / EDGES_PER_BAND).min(crossed).max(1);
        #[expect(
            clippy::cast_precision_loss,
            reason = "a count of bands is far below 2^52"
        )]
        let band = if height > 0.0 {
            height / count as f64
        } else {
            1.0
        };
        let mut shell = Self {
            ring,
            area,
            min_y,
            max_y,
            band,
            bands: vec![Vec::new(); count],
        };
        for index in 0..shell.ring.0.len() - 1 {
            let (a, b) = (shell.ring.0[index], shell.ring.0[index + 1]);
            for band in shell.band_of(a.y.min(b.y))..=shell.band_of(a.y.max(b.y)) {
                shell.bands[band].push(index);
            }
        }
        shell
    }

    /// The band a height between the ring's lowest and highest falls in.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a height within the ring's span is a non-negative number of bands, capped at the last"
    )]
    fn band_of(&self, y: f64) -> usize {
        (((y - self.min_y) / self.band).max(0.0) as usize).min(self.bands.len() - 1)
    }

    /// Whether `vertex` lies inside the ring or on it, by casting a ray to the right and
    /// counting the edges it crosses.
    fn encloses(&self, vertex: Coord<f64>) -> bool {
        if vertex.y < self.min_y || vertex.y > self.max_y {
            return false;
        }
        let mut inside = false;
        for &index in &self.bands[self.band_of(vertex.y)] {
            let (a, b) = (self.ring.0[index], self.ring.0[index + 1]);
            let along = (b.x - a.x) * (vertex.y - a.y) - (b.y - a.y) * (vertex.x - a.x);
            if along == 0.0
                && vertex.x >= a.x.min(b.x)
                && vertex.x <= a.x.max(b.x)
                && vertex.y >= a.y.min(b.y)
                && vertex.y <= a.y.max(b.y)
            {
                return true;
            }
            if (a.y > vertex.y) != (b.y > vertex.y) {
                let crossing = a.x + (vertex.y - a.y) * (b.x - a.x) / (b.y - a.y);
                if vertex.x < crossing {
                    inside = !inside;
                }
            }
        }
        inside
    }
}

/// Twice the signed area of a closed ring: positive when it winds counter-clockwise.
fn signed_area(ring: &LineString<f64>) -> f64 {
    ring.0
        .windows(2)
        .map(|pair| pair[0].x * pair[1].y - pair[1].x * pair[0].y)
        .sum()
}

/// Reads the parts of a polyline or of a polygon, as one list of coordinates each.
fn parts(bytes: &mut Bytes<'_>) -> std::result::Result<Vec<Vec<Coord<f64>>>, Underflow> {
    skip_envelope(bytes)?;
    let num_parts = usize::try_from(bytes.i32_le()?).map_err(|_| Underflow)?;
    let num_points = bytes.i32_le()?;
    // Each part holds a four byte offset, so a count the record cannot hold is refused
    // before anything is allocated for it.
    if num_parts > bytes.remaining() / 4 {
        return Err(Underflow);
    }

    // The offset of the first vertex of every part, followed by the end of the last part, so
    // that each part is the range between two consecutive entries.
    let mut offsets = Vec::with_capacity(num_parts + 1);
    for _ in 0..num_parts {
        offsets.push(usize::try_from(bytes.i32_le()?).map_err(|_| Underflow)?);
    }
    let mut coordinates = coordinates(bytes, num_points)?;
    offsets.push(coordinates.len());

    let mut parts = Vec::with_capacity(num_parts);
    for i in (0..num_parts).rev() {
        if offsets[i] > offsets[i + 1] {
            return Err(Underflow);
        }
        parts.push(coordinates.split_off(offsets[i]));
    }
    parts.reverse();
    Ok(parts)
}

fn coordinates(
    bytes: &mut Bytes<'_>,
    count: i32,
) -> std::result::Result<Vec<Coord<f64>>, Underflow> {
    // Checked before allocating, so that a corrupt count cannot ask for a vector the record
    // could never fill.
    let count = usize::try_from(count).map_err(|_| Underflow)?;
    if count > bytes.remaining() / 16 {
        return Err(Underflow);
    }
    let mut coordinates = Vec::with_capacity(count);
    for _ in 0..count {
        let x = bytes.f64_le()?;
        let y = bytes.f64_le()?;
        coordinates.push(Coord { x, y });
    }
    Ok(coordinates)
}

/// Every geometry but a point repeats its own bounds, which its coordinates already give.
fn skip_envelope(bytes: &mut Bytes<'_>) -> std::result::Result<(), Underflow> {
    bytes.skip(32)
}

/// A record ran out before what it describes was read: it declares more content than it
/// carries.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Underflow;

/// Fields read in order from the content of a record, where running out of content is what
/// a malformed record looks like from inside.
#[derive(Debug)]
pub(crate) struct Bytes<'a>(pub(crate) &'a [u8]);

impl<'a> Bytes<'a> {
    pub(crate) fn remaining(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn slice(&mut self, len: usize) -> std::result::Result<&'a [u8], Underflow> {
        if len > self.0.len() {
            return Err(Underflow);
        }
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        Ok(head)
    }

    pub(crate) fn skip(&mut self, len: usize) -> std::result::Result<(), Underflow> {
        self.slice(len).map(|_| ())
    }

    fn take<const N: usize>(&mut self) -> std::result::Result<[u8; N], Underflow> {
        self.slice(N)
            .map(|bytes| bytes.try_into().expect("a slice of N bytes"))
    }

    pub(crate) fn i32_be(&mut self) -> std::result::Result<i32, Underflow> {
        self.take().map(i32::from_be_bytes)
    }

    pub(crate) fn i32_le(&mut self) -> std::result::Result<i32, Underflow> {
        self.take().map(i32::from_le_bytes)
    }

    pub(crate) fn i64_le(&mut self) -> std::result::Result<i64, Underflow> {
        self.take().map(i64::from_le_bytes)
    }

    pub(crate) fn f64_le(&mut self) -> std::result::Result<f64, Underflow> {
        self.take().map(f64::from_le_bytes)
    }
}

#[cfg(test)]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "the fixtures are built from counts that fit their fields"
)]
pub(crate) mod tests {
    use geo::Area;

    use super::*;

    /// The bytes of a `.shp` file holding the given record contents.
    pub(crate) fn shapefile(shape_type: i32, records: &[Vec<u8>]) -> Vec<u8> {
        let content: usize = records.iter().map(|record| 8 + record.len()).sum();
        let mut buffer = vec![0u8; 100];
        buffer[0..4].copy_from_slice(&FILE_CODE.to_be_bytes());
        buffer[24..28].copy_from_slice(&((50 + content / 2) as i32).to_be_bytes());
        buffer[28..32].copy_from_slice(&1000i32.to_le_bytes());
        buffer[32..36].copy_from_slice(&shape_type.to_le_bytes());
        for (offset, value) in [(36, 1.0f64), (44, 2.0), (52, 3.0), (60, 4.0)] {
            buffer[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
        }
        for (index, record) in records.iter().enumerate() {
            buffer.extend_from_slice(&(index as i32 + 1).to_be_bytes());
            buffer.extend_from_slice(&((record.len() / 2) as i32).to_be_bytes());
            buffer.extend_from_slice(record);
        }
        buffer
    }

    fn decoder(shape_type: ShapeType, records: &[Vec<u8>]) -> Geometries<Vec<u8>> {
        Geometries::new(shapefile(shape_type.code(), records)).unwrap()
    }

    fn geometry(decoder: &mut Geometries<Vec<u8>>) -> Option<Geometry<f64>> {
        decoder.next().unwrap().expect("a record").1
    }

    pub(crate) fn null_shape() -> Vec<u8> {
        0i32.to_le_bytes().to_vec()
    }

    pub(crate) fn point(x: f64, y: f64) -> Vec<u8> {
        let mut record = 1i32.to_le_bytes().to_vec();
        record.extend_from_slice(&x.to_le_bytes());
        record.extend_from_slice(&y.to_le_bytes());
        record
    }

    fn multi_point(points: &[[f64; 2]]) -> Vec<u8> {
        let mut record = 8i32.to_le_bytes().to_vec();
        record.extend_from_slice(&[0u8; 32]);
        record.extend_from_slice(&(points.len() as i32).to_le_bytes());
        for [x, y] in points {
            record.extend_from_slice(&x.to_le_bytes());
            record.extend_from_slice(&y.to_le_bytes());
        }
        record
    }

    /// The content of a polyline or polygon record, one list of vertices per part.
    pub(crate) fn shape(shape_type: i32, parts: &[&[[f64; 2]]]) -> Vec<u8> {
        let mut record = shape_type.to_le_bytes().to_vec();
        record.extend_from_slice(&[0u8; 32]);
        record.extend_from_slice(&(parts.len() as i32).to_le_bytes());
        let vertices: usize = parts.iter().map(|part| part.len()).sum();
        record.extend_from_slice(&(vertices as i32).to_le_bytes());
        let mut offset = 0usize;
        for part in parts {
            record.extend_from_slice(&(offset as i32).to_le_bytes());
            offset += part.len();
        }
        for part in parts {
            for [x, y] in *part {
                record.extend_from_slice(&x.to_le_bytes());
                record.extend_from_slice(&y.to_le_bytes());
            }
        }
        record
    }

    /// A closed rectangular ring, wound the way the specification winds an outer ring.
    pub(crate) fn clockwise(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Vec<[f64; 2]> {
        vec![
            [min_x, min_y],
            [min_x, max_y],
            [max_x, max_y],
            [max_x, min_y],
            [min_x, min_y],
        ]
    }

    /// A closed rectangular ring, wound the way the specification winds a hole.
    fn counter_clockwise(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Vec<[f64; 2]> {
        vec![
            [min_x, min_y],
            [max_x, min_y],
            [max_x, max_y],
            [min_x, max_y],
            [min_x, min_y],
        ]
    }

    #[test]
    fn reads_the_header() {
        let decoder = decoder(ShapeType::Point, &[]);
        assert_eq!(decoder.header().shape_type, ShapeType::Point);
        // The header interleaves the bounds as xmin, ymin, xmax, ymax.
        assert_eq!(
            decoder.header().bounds,
            Rect::new(Coord { x: 1.0, y: 2.0 }, Coord { x: 3.0, y: 4.0 })
        );
    }

    #[test]
    fn reads_points() {
        let mut decoder = decoder(ShapeType::Point, &[point(1.0, 2.0), point(3.0, 4.0)]);
        assert_eq!(
            decoder.next().unwrap(),
            Some((1, Some(Point::new(1.0, 2.0).into())))
        );
        assert_eq!(
            decoder.next().unwrap(),
            Some((2, Some(Point::new(3.0, 4.0).into())))
        );
        assert_eq!(decoder.next().unwrap(), None);
    }

    #[test]
    fn reads_a_null_shape_as_no_geometry() {
        let mut decoder = decoder(ShapeType::Point, &[null_shape(), point(1.0, 2.0)]);
        assert_eq!(geometry(&mut decoder), None);
        assert!(matches!(geometry(&mut decoder), Some(Geometry::Point(_))));
    }

    #[test]
    fn reads_multi_points() {
        let mut decoder = decoder(
            ShapeType::MultiPoint,
            &[multi_point(&[[1.0, 2.0], [3.0, 4.0]])],
        );
        let Some(Geometry::MultiPoint(points)) = geometry(&mut decoder) else {
            panic!("a multipoint")
        };
        assert_eq!(points.0.len(), 2);
    }

    #[test]
    fn reads_a_single_part_polyline_as_a_line_string() {
        let mut decoder = decoder(
            ShapeType::Polyline,
            &[shape(3, &[&[[0.0, 0.0], [1.0, 1.0], [2.0, 0.0]]])],
        );
        let Some(Geometry::LineString(line)) = geometry(&mut decoder) else {
            panic!("a line string")
        };
        assert_eq!(line.0.len(), 3);
    }

    #[test]
    fn keeps_the_parts_of_a_multipart_polyline_apart() {
        let mut decoder = decoder(
            ShapeType::Polyline,
            &[shape(
                3,
                &[&[[0.0, 0.0], [1.0, 1.0]], &[[10.0, 10.0], [11.0, 11.0]]],
            )],
        );
        let Some(Geometry::MultiLineString(lines)) = geometry(&mut decoder) else {
            panic!("a multi line string")
        };
        assert_eq!(lines.0.len(), 2);
        assert_eq!(lines.0[0].0.len(), 2);
        assert_eq!(lines.0[1].0.len(), 2);
    }

    #[test]
    fn reads_a_polygon_without_holes() {
        let mut decoder = decoder(
            ShapeType::Polygon,
            &[shape(5, &[&clockwise(0.0, 0.0, 10.0, 10.0)])],
        );
        let Some(Geometry::Polygon(polygon)) = geometry(&mut decoder) else {
            panic!("a polygon")
        };
        assert_eq!(polygon.interiors().len(), 0);
        assert!((polygon.unsigned_area() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn reads_a_counter_clockwise_ring_as_a_hole() {
        let mut decoder = decoder(
            ShapeType::Polygon,
            &[shape(
                5,
                &[
                    &clockwise(0.0, 0.0, 10.0, 10.0),
                    &counter_clockwise(2.0, 2.0, 8.0, 8.0),
                ],
            )],
        );
        let Some(Geometry::Polygon(polygon)) = geometry(&mut decoder) else {
            panic!("a polygon")
        };
        assert_eq!(polygon.interiors().len(), 1);
        assert!((polygon.unsigned_area() - (100.0 - 36.0)).abs() < 1e-9);
    }

    #[test]
    fn gives_each_hole_to_the_smallest_ring_that_encloses_it() {
        // A ring inside the hole of a larger ring owns the holes it encloses itself.
        let mut decoder = decoder(
            ShapeType::Polygon,
            &[shape(
                5,
                &[
                    &clockwise(0.0, 0.0, 100.0, 100.0),
                    &counter_clockwise(10.0, 10.0, 90.0, 90.0),
                    &clockwise(20.0, 20.0, 80.0, 80.0),
                    &counter_clockwise(30.0, 30.0, 70.0, 70.0),
                ],
            )],
        );
        let Some(Geometry::MultiPolygon(polygons)) = geometry(&mut decoder) else {
            panic!("a multi polygon")
        };
        assert_eq!(polygons.0.len(), 2);
        assert!((polygons.0[0].unsigned_area() - (100.0 * 100.0 - 80.0 * 80.0)).abs() < 1e-9);
        assert!((polygons.0[1].unsigned_area() - (60.0 * 60.0 - 40.0 * 40.0)).abs() < 1e-9);
    }

    #[test]
    fn reads_rings_as_outer_rings_when_the_writer_orders_them_all_counter_clockwise() {
        let mut decoder = decoder(
            ShapeType::Polygon,
            &[shape(
                5,
                &[
                    &counter_clockwise(0.0, 0.0, 10.0, 10.0),
                    &counter_clockwise(20.0, 0.0, 30.0, 10.0),
                ],
            )],
        );
        let Some(Geometry::MultiPolygon(polygons)) = geometry(&mut decoder) else {
            panic!("a multi polygon")
        };
        assert_eq!(polygons.0.len(), 2);
        assert!((polygons.unsigned_area() - 200.0).abs() < 1e-9);
    }

    #[test]
    fn moves_to_the_next_record_by_the_length_the_record_declares() {
        // A record longer than the geometry it holds, which the reader must skip past whole.
        let mut padded = point(1.0, 2.0);
        padded.extend_from_slice(&[0u8; 16]);
        let mut decoder = decoder(ShapeType::Point, &[padded, point(3.0, 4.0)]);
        assert!(matches!(geometry(&mut decoder), Some(Geometry::Point(_))));
        assert_eq!(geometry(&mut decoder), Some(Point::new(3.0, 4.0).into()));
    }

    #[test]
    fn rejects_a_file_that_is_not_a_shapefile() {
        let mut buffer = shapefile(ShapeType::Point.code(), &[point(1.0, 2.0)]);
        buffer[0..4].copy_from_slice(&1234i32.to_be_bytes());
        assert!(matches!(
            Geometries::new(buffer).unwrap_err(),
            Error::NotAShapefile
        ));
        assert!(matches!(
            Geometries::new(vec![0u8; 50]).unwrap_err(),
            Error::NotAShapefile
        ));
    }

    #[test]
    fn rejects_a_record_longer_than_the_file() {
        let mut buffer = shapefile(ShapeType::Point.code(), &[point(1.0, 2.0)]);
        // The content length of the first record, in 16 bit words, at the offset the header
        // ends at.
        buffer[104..108].copy_from_slice(&1_000_000i32.to_be_bytes());
        let mut decoder = Geometries::new(buffer).unwrap();
        assert!(matches!(
            decoder.next().unwrap_err(),
            Error::Malformed { .. }
        ));
    }

    #[test]
    fn rejects_a_record_that_declares_more_vertices_than_it_holds() {
        let mut record = shape(3, &[&[[0.0, 0.0], [1.0, 1.0]]]);
        record[40..44].copy_from_slice(&1_000_000i32.to_le_bytes());
        let mut decoder = decoder(ShapeType::Polyline, &[record]);
        assert!(matches!(
            decoder.next().unwrap_err(),
            Error::Malformed { .. }
        ));
    }

    #[test]
    fn rejects_an_unknown_shape_type() {
        let mut decoder = decoder(ShapeType::Point, &[99i32.to_le_bytes().to_vec()]);
        assert!(matches!(
            decoder.next().unwrap_err(),
            Error::Malformed { .. }
        ));
    }

    #[test]
    fn rejects_multipatch_geometries() {
        let record = ShapeType::MultiPatch.code().to_le_bytes().to_vec();
        let mut decoder = decoder(ShapeType::MultiPatch, &[record]);
        assert!(matches!(
            decoder.next().unwrap_err(),
            Error::Multipatch { record: 1 }
        ));
    }

    #[test]
    fn builds_rings_the_specification_would_recognize() {
        // Guards the fixtures themselves: the tests above mean nothing if the windings are
        // swapped.
        let ring = |part: Vec<[f64; 2]>| {
            LineString::from(part.into_iter().map(Coord::from).collect::<Vec<_>>())
        };
        assert!(signed_area(&ring(clockwise(0.0, 0.0, 1.0, 1.0))) < 0.0);
        assert!(signed_area(&ring(counter_clockwise(0.0, 0.0, 1.0, 1.0))) > 0.0);
    }

    /// A ring that runs from top to bottom and back with every edge has each of them in every
    /// band. The bands then hold a bounded number of edges per vertex, not the square of them.
    #[test]
    fn a_comb_is_indexed_in_proportion_to_its_teeth() {
        let teeth = 5_000;
        let mut ring: Vec<Coord<f64>> = (0..2 * teeth)
            .map(|i| Coord {
                x: f64::from(i),
                y: f64::from(i % 2),
            })
            .collect();
        ring.push(ring[0]);
        let edges = ring.len() - 1;
        let shell = Shell::new(LineString::new(ring));
        let held: usize = shell.bands.iter().map(Vec::len).sum();
        assert!(held <= 20 * edges, "{held} entries for {edges} edges");
        assert!(shell.encloses(Coord { x: 1.0, y: 0.5 }));
        assert!(!shell.encloses(Coord { x: 2.0, y: 0.9 }));
    }
}
