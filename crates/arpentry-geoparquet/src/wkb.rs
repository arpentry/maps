//! Well-known binary, the encoding a GeoParquet column stores its geometries in.
//!
//! A geometry starts with the order of its bytes and its type, and a collection repeats both
//! for each of its parts. The type is read in the ISO form, where each dimension past the
//! second adds to it by the thousand, and in the extended form PostGIS writes, where high
//! bits flag those dimensions and a reference system may follow. Either way the numbers
//! past the first two of a position are read and dropped: the pipeline is two-dimensional.
//!
//! - OGC Simple Feature Access, part 1, §8.2: <https://www.ogc.org/standard/sfa/>

use geo::{
    Coord, Geometry, GeometryCollection, LineString, MultiLineString, MultiPoint, MultiPolygon,
    Point, Polygon,
};

/// Why a geometry does not decode.
pub(crate) type Reason = &'static str;

const TRUNCATED: Reason = "it ends before the geometry does";

/// How deep collections may nest. A collection costs nine bytes to open and a frame of the
/// stack to read, so without a bound a cell of a megabyte would run the stack out.
const MAX_DEPTH: usize = 64;

/// The flags of the extended form, above the type.
const EWKB_Z: u32 = 0x8000_0000;
const EWKB_M: u32 = 0x4000_0000;
const EWKB_SRID: u32 = 0x2000_0000;

/// Decodes one geometry, or `None` for an empty point, which WKB spells as a point whose
/// coordinates are not numbers and which `geo` has no value for. An empty geometry of any
/// other type is that type with nothing in it.
pub(crate) fn decode(bytes: &[u8]) -> Result<Option<Geometry<f64>>, Reason> {
    let mut wkb = Wkb { bytes, at: 0 };
    let geometry = wkb.geometry(MAX_DEPTH)?;
    if wkb.at == bytes.len() {
        Ok(geometry)
    } else {
        Err("bytes follow the geometry")
    }
}

/// What precedes the coordinates of a geometry.
struct Header {
    /// Whether its numbers are little-endian.
    little: bool,
    /// Its type, without the dimensions: 1 for a point up to 7 for a collection.
    kind: u32,
    /// How many numbers a position takes: two, and one each for a height and a measure.
    dimensions: usize,
}

/// The bytes of a geometry, read from front to back.
struct Wkb<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Wkb<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], Reason> {
        let end = self.at.checked_add(N).ok_or(TRUNCATED)?;
        let bytes = self.bytes.get(self.at..end).ok_or(TRUNCATED)?;
        self.at = end;
        bytes.try_into().map_err(|_| TRUNCATED)
    }

    fn u32(&mut self, little: bool) -> Result<u32, Reason> {
        let bytes = self.take()?;
        Ok(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn f64(&mut self, little: bool) -> Result<f64, Reason> {
        let bytes = self.take()?;
        Ok(if little {
            f64::from_le_bytes(bytes)
        } else {
            f64::from_be_bytes(bytes)
        })
    }

    /// A count, checked against the bytes left, so that a corrupt one fails rather than
    /// asks for memory: each of the items it counts takes at least `size` bytes.
    fn count(&mut self, little: bool, size: usize) -> Result<usize, Reason> {
        let count = usize::try_from(self.u32(little)?).map_err(|_| TRUNCATED)?;
        if count.saturating_mul(size) > self.bytes.len() - self.at {
            return Err(TRUNCATED);
        }
        Ok(count)
    }

    fn header(&mut self) -> Result<Header, Reason> {
        let little = match self.take::<1>()? {
            [0] => false,
            [1] => true,
            _ => return Err("its byte order is neither 0 nor 1"),
        };
        let code = self.u32(little)?;
        let types = code & !(EWKB_Z | EWKB_M | EWKB_SRID);
        let (z, m) = match types / 1000 {
            0 => (code & EWKB_Z != 0, code & EWKB_M != 0),
            1 => (true, false),
            2 => (false, true),
            3 => (true, true),
            _ => return Err("its type is not one of the specification's"),
        };
        if code & EWKB_SRID != 0 {
            self.u32(little)?;
        }
        Ok(Header {
            little,
            kind: types % 1000,
            dimensions: 2 + usize::from(z) + usize::from(m),
        })
    }

    /// A geometry of any type, in which collections nest at most `depth` deep.
    fn geometry(&mut self, depth: usize) -> Result<Option<Geometry<f64>>, Reason> {
        let header = self.header()?;
        let geometry: Geometry<f64> = match header.kind {
            1 => return Ok(self.point(&header)?.map(Geometry::Point)),
            2 => self.line(&header)?.into(),
            3 => self.polygon(&header)?.into(),
            4 => {
                let points = self.parts(&header, 1, Self::point)?;
                MultiPoint::new(points.into_iter().flatten().collect()).into()
            }
            5 => MultiLineString::new(self.parts(&header, 2, Self::line)?).into(),
            6 => MultiPolygon::new(self.parts(&header, 3, Self::polygon)?).into(),
            7 => {
                let depth = depth
                    .checked_sub(1)
                    .ok_or("its collections nest too deep")?;
                // Grown rather than reserved: every level could claim the bytes left anew.
                let mut parts = Vec::new();
                for _ in 0..self.count(header.little, 5)? {
                    parts.extend(self.geometry(depth)?);
                }
                Geometry::GeometryCollection(GeometryCollection::new_from(parts))
            }
            _ => return Err("its type is not one of the specification's"),
        };
        Ok(Some(geometry))
    }

    /// The parts of a multi-geometry: their count, then each with a header of its own,
    /// which must be of `kind`.
    fn parts<T>(
        &mut self,
        outer: &Header,
        kind: u32,
        part: impl Fn(&mut Self, &Header) -> Result<T, Reason>,
    ) -> Result<Vec<T>, Reason> {
        let count = self.count(outer.little, 5)?;
        let mut parts = Vec::with_capacity(count);
        for _ in 0..count {
            let header = self.header()?;
            if header.kind != kind {
                return Err("a part of a multi-geometry is of another type");
            }
            parts.push(part(self, &header)?);
        }
        Ok(parts)
    }

    fn coord(&mut self, header: &Header) -> Result<Coord<f64>, Reason> {
        let x = self.f64(header.little)?;
        let y = self.f64(header.little)?;
        for _ in 2..header.dimensions {
            self.f64(header.little)?;
        }
        Ok(Coord { x, y })
    }

    fn point(&mut self, header: &Header) -> Result<Option<Point<f64>>, Reason> {
        let coord = self.coord(header)?;
        Ok((!coord.x.is_nan() || !coord.y.is_nan()).then(|| coord.into()))
    }

    fn line(&mut self, header: &Header) -> Result<LineString<f64>, Reason> {
        let count = self.count(header.little, 8 * header.dimensions)?;
        let mut coords = Vec::with_capacity(count);
        for _ in 0..count {
            coords.push(self.coord(header)?);
        }
        Ok(LineString::new(coords))
    }

    /// A polygon: its exterior ring, then its holes. One without rings is empty.
    fn polygon(&mut self, header: &Header) -> Result<Polygon<f64>, Reason> {
        let count = self.count(header.little, 4)?;
        let mut rings = Vec::with_capacity(count);
        for _ in 0..count {
            rings.push(self.line(header)?);
        }
        let mut rings = rings.into_iter();
        let exterior = rings.next().unwrap_or_else(|| LineString::new(Vec::new()));
        Ok(Polygon::new(exterior, rings.collect()))
    }
}

#[cfg(test)]
mod tests {
    use geo::{coord, line_string, polygon};

    use super::*;

    /// The WKB of a geometry, built a piece at a time.
    #[derive(Default)]
    struct Builder {
        bytes: Vec<u8>,
        big: bool,
    }

    impl Builder {
        fn big() -> Self {
            Self {
                big: true,
                ..Self::default()
            }
        }

        fn header(mut self, code: u32) -> Self {
            self.bytes.push(u8::from(!self.big));
            self.u32(code)
        }

        fn u32(mut self, value: u32) -> Self {
            let bytes = if self.big {
                value.to_be_bytes()
            } else {
                value.to_le_bytes()
            };
            self.bytes.extend_from_slice(&bytes);
            self
        }

        fn numbers(mut self, values: &[f64]) -> Self {
            for value in values {
                let bytes = if self.big {
                    value.to_be_bytes()
                } else {
                    value.to_le_bytes()
                };
                self.bytes.extend_from_slice(&bytes);
            }
            self
        }

        fn ring(self, coords: &[[f64; 2]]) -> Self {
            let count = u32::try_from(coords.len()).unwrap();
            coords
                .iter()
                .fold(self.u32(count), |builder, xy| builder.numbers(xy))
        }

        fn square(self, min: f64, max: f64) -> Self {
            self.header(3).u32(1).ring(&[
                [min, min],
                [max, min],
                [max, max],
                [min, max],
                [min, min],
            ])
        }
    }

    fn square(min: f64, max: f64) -> Polygon<f64> {
        polygon![(x: min, y: min), (x: max, y: min), (x: max, y: max), (x: min, y: max)]
    }

    #[test]
    fn decodes_points_in_either_byte_order() {
        let little = Builder::default().header(1).numbers(&[7.5, 46.5]).bytes;
        let big = Builder::big().header(1).numbers(&[7.5, 46.5]).bytes;
        let point = Some(Geometry::Point(Point::new(7.5, 46.5)));
        assert_eq!(decode(&little), Ok(point.clone()));
        assert_eq!(decode(&big), Ok(point));
    }

    #[test]
    fn an_empty_point_is_no_geometry() {
        let empty = Builder::default().header(1).numbers(&[f64::NAN, f64::NAN]);
        assert_eq!(decode(&empty.bytes), Ok(None));
    }

    #[test]
    fn decodes_a_polygon_with_a_hole() {
        let wkb = Builder::default()
            .header(3)
            .u32(2)
            .ring(&[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0], [0.0, 0.0]])
            .ring(&[[1.0, 1.0], [1.0, 2.0], [2.0, 2.0], [2.0, 1.0], [1.0, 1.0]]);
        let Some(Geometry::Polygon(polygon)) = decode(&wkb.bytes).unwrap() else {
            panic!("a polygon")
        };
        assert_eq!(polygon.exterior(), square(0.0, 4.0).exterior());
        assert_eq!(polygon.interiors().len(), 1);
    }

    #[test]
    fn decodes_the_parts_of_a_multipolygon() {
        let wkb = Builder::default()
            .header(6)
            .u32(2)
            .square(0.0, 1.0)
            .square(2.0, 3.0);
        let expected = MultiPolygon::new(vec![square(0.0, 1.0), square(2.0, 3.0)]);
        assert_eq!(decode(&wkb.bytes), Ok(Some(expected.into())));
    }

    #[test]
    fn drops_heights_and_measures_in_both_forms() {
        let iso = Builder::default()
            .header(3002)
            .u32(2)
            .numbers(&[0.0, 1.0, 100.0, 5.0, 2.0, 3.0, 200.0, 6.0]);
        let extended = Builder::default()
            .header(2 | EWKB_Z | EWKB_SRID)
            .u32(4326)
            .u32(2)
            .numbers(&[0.0, 1.0, 100.0, 2.0, 3.0, 200.0]);
        let line = Some(Geometry::LineString(
            line_string![(x: 0.0, y: 1.0), (x: 2.0, y: 3.0)],
        ));
        assert_eq!(decode(&iso.bytes), Ok(line.clone()));
        assert_eq!(decode(&extended.bytes), Ok(line));
    }

    #[test]
    fn decodes_a_collection_of_mixed_parts() {
        let wkb = Builder::default()
            .header(7)
            .u32(2)
            .header(1)
            .numbers(&[1.0, 2.0])
            .square(0.0, 1.0);
        let Some(Geometry::GeometryCollection(collection)) = decode(&wkb.bytes).unwrap() else {
            panic!("a collection")
        };
        assert_eq!(
            collection.0[0],
            Point::from(coord! { x: 1.0, y: 2.0 }).into()
        );
        assert_eq!(collection.0[1], square(0.0, 1.0).into());
    }

    #[test]
    fn decodes_collections_within_collections_but_not_without_end() {
        let nested = |depth: usize| {
            let wkb = (0..depth).fold(Builder::default(), |wkb, _| wkb.header(7).u32(1));
            wkb.header(1).numbers(&[1.0, 2.0]).bytes
        };
        assert!(decode(&nested(3)).is_ok());
        // Nine bytes a level: a cell of a megabyte is a hundred thousand of them.
        assert!(decode(&nested(100_000)).is_err());
    }

    #[test]
    fn refuses_what_is_not_wkb() {
        let truncated = Builder::default().header(3).u32(1).u32(5).numbers(&[0.0]);
        assert_eq!(decode(&truncated.bytes), Err(TRUNCATED));
        // A count no file could hold fails before it allocates.
        let huge = Builder::default().header(2).u32(u32::MAX);
        assert_eq!(decode(&huge.bytes), Err(TRUNCATED));
        let order = [2, 1, 0, 0, 0];
        assert!(decode(&order).is_err());
        let unknown = Builder::default().header(17).numbers(&[0.0, 0.0]);
        assert!(decode(&unknown.bytes).is_err());
        let mixed = Builder::default()
            .header(6)
            .u32(1)
            .header(1)
            .numbers(&[0.0, 0.0]);
        assert!(decode(&mixed.bytes).is_err());
        let trailing = Builder::default().header(1).numbers(&[0.0, 0.0, 0.0]);
        assert!(decode(&trailing.bytes).is_err());
    }
}
