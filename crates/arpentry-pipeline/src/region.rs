//! What a join asks of the areas it probes: whether one holds a point.
//!
//! The question is asked once for every feature joined, and the areas asked about are the
//! same ones over and over: every street of a country lies in that country, whose outline
//! has fifty thousand vertices in Switzerland and can have a million where it follows a
//! coast. Decoding the outline for each street and walking round all of it was nearly the
//! whole cost of the gazetteer's joins. So a [`Region`] is decoded once and keeps its edges
//! sorted into horizontal bands, and [`Regions`] keeps the regions the last features asked
//! about for the next ones to ask again.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use arpentry_collection::FeatureRef;
use geo::{Contains, Coord, GeoNum, Geometry, Kernel, Orientation, Point, Polygon};

/// The vertices from which an area is worth indexing rather than walking round: below it,
/// walking round every edge costs less than building the bands would. Over Switzerland's
/// joins, anything from 16 to 64 measured the same, and 256 a tenth slower.
const INDEXED: usize = 64;

/// The edges per band an index aims at. One measured slower, the bands costing more to
/// build than they saved; four and sixteen measured the same.
const EDGES_PER_BAND: usize = 4;

/// A geometry, decoded and ready to say whether it holds a point.
///
/// [`contains`](Self::contains) answers what [`geo::Contains`] answers for the geometry,
/// to the bit, on the boundary too. A large area answers from bands: which edges to look
/// at is the index's choice, but what each edge says is `geo`'s own test, the robust one,
/// and every edge left out is one that cannot change the answer.
pub(crate) enum Region {
    /// A small shape, or one that is not an area, asked as `geo` asks it.
    Plain(Geometry<f64>),
    /// An area with enough edges to index.
    Banded(Bands),
}

impl Region {
    pub(crate) fn new(geometry: Geometry<f64>) -> Self {
        let polygons: &[Polygon<f64>] = match &geometry {
            Geometry::Polygon(polygon) => std::slice::from_ref(polygon),
            Geometry::MultiPolygon(polygons) => &polygons.0,
            _ => return Self::Plain(geometry),
        };
        match Bands::new(polygons) {
            Some(bands) => Self::Banded(bands),
            None => Self::Plain(geometry),
        }
    }

    /// Whether the point is inside: in the interior, not on the boundary.
    pub(crate) fn contains(&self, at: Point<f64>) -> bool {
        match self {
            Self::Plain(geometry) => geometry.contains(&at),
            Self::Banded(bands) => bands.contains(at.0),
        }
    }
}

/// The rings of one or more polygons, their edges sorted into horizontal bands.
///
/// `geo` decides whether a ring holds a point by the winding number: it walks round every
/// edge and counts those that cross the horizontal line through the point, to its right.
/// An edge whose span in y does not reach the point's y adds nothing and cannot put the
/// point on the boundary, whatever the rest of the test says. So it is enough to look at
/// the edges of the band the point's y falls in, which holds every edge reaching that band
/// and a few more besides.
pub(crate) struct Bands {
    /// Every ring's vertices, one ring after the other, as the polygons hold them.
    coords: Vec<Coord<f64>>,
    /// Where each ring lies in `coords`, and what it is to its polygon.
    rings: Vec<Ring>,
    /// The lowest and highest y of any edge, how many bands a unit of y holds, and the
    /// number of the last band.
    bottom: f64,
    top: f64,
    scale: f64,
    last: usize,
    /// The edges of band `b` are `edges[starts[b]..starts[b + 1]]`, each named by the
    /// position of its first vertex in `coords`, in increasing order.
    starts: Vec<u32>,
    edges: Vec<u32>,
}

/// One ring: its vertices are `coords[start..end]`.
struct Ring {
    start: u32,
    end: u32,
    /// The polygon it bounds, by position.
    polygon: u32,
    /// Whether it is a hole in that polygon rather than its outline.
    hole: bool,
}

impl Bands {
    /// The bands over some polygons' rings, or `None` when they are too small to be worth
    /// it, too large to number in 32 bits, or have a ring of a single point, which `geo`
    /// treats apart from its edges.
    fn new(polygons: &[Polygon<f64>]) -> Option<Self> {
        let vertices: usize = polygons
            .iter()
            .map(|polygon| {
                polygon.exterior().0.len()
                    + polygon
                        .interiors()
                        .iter()
                        .map(|hole| hole.0.len())
                        .sum::<usize>()
            })
            .sum();
        // The bands list at most three entries per edge, numbered in 32 bits.
        if vertices < INDEXED || vertices > (u32::MAX / 4) as usize {
            return None;
        }

        let mut coords = Vec::with_capacity(vertices);
        let mut rings = Vec::new();
        for (number, polygon) in polygons.iter().enumerate() {
            let outline = std::iter::once((polygon.exterior(), false));
            let holes = polygon.interiors().iter().map(|hole| (hole, true));
            for (ring, hole) in outline.chain(holes) {
                if ring.0.len() == 1 {
                    return None;
                }
                let start = coords.len();
                coords.extend_from_slice(&ring.0);
                rings.push(Ring {
                    start: u32::try_from(start).ok()?,
                    end: u32::try_from(coords.len()).ok()?,
                    polygon: u32::try_from(number).ok()?,
                    hole,
                });
            }
        }

        let mut bands = Self {
            coords,
            rings,
            bottom: f64::INFINITY,
            top: f64::NEG_INFINITY,
            scale: 0.0,
            last: 0,
            starts: Vec::new(),
            edges: Vec::new(),
        };
        bands.divide();
        bands.list();
        Some(bands)
    }

    /// Divides the area's height into bands.
    ///
    /// As many as keep a few edges in each, but no more than the edges' rise allows: an
    /// edge is listed in every band it reaches, so bands thin beside a long straight border
    /// would list it thousands of times. With no more bands than the edges number times the
    /// area's height over their total rise, the bands list each edge three times at most on
    /// average, whatever the shape.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "counts far below 2^52, and a ratio of positive lengths"
    )]
    fn divide(&mut self) {
        let (mut bottom, mut top, mut rise) = (f64::INFINITY, f64::NEG_INFINITY, 0.0);
        let mut edges = 0usize;
        for first in self.firsts() {
            let (a, b) = self.edge(first);
            bottom = bottom.min(a.y.min(b.y));
            top = top.max(a.y.max(b.y));
            rise += (b.y - a.y).abs();
            edges += 1;
        }
        let height = top - bottom;
        let count = if height > 0.0 && height.is_finite() && rise > 0.0 {
            (edges / EDGES_PER_BAND)
                .min((edges as f64 * height / rise) as usize)
                .max(1)
        } else {
            1
        };
        self.bottom = bottom;
        self.top = top;
        self.last = count - 1;
        self.scale = if count > 1 {
            count as f64 / height
        } else {
            0.0
        };
    }

    /// Lists each edge in the bands it reaches: counted first, then placed, so that each
    /// band's edges are one run of `edges`, in the order of `coords`.
    fn list(&mut self) {
        let count = self.last + 1;
        let mut starts = vec![0u32; count + 1];
        for first in self.firsts() {
            for band in self.span(first) {
                starts[band + 1] += 1;
            }
        }
        for band in 0..count {
            starts[band + 1] += starts[band];
        }
        let mut edges = vec![0; starts[count] as usize];
        let mut next = starts[..count].to_vec();
        for first in self.firsts() {
            for band in self.span(first) {
                edges[next[band] as usize] = first;
                next[band] += 1;
            }
        }
        self.starts = starts;
        self.edges = edges;
    }

    /// Every edge, named by the position of its first vertex in `coords`.
    fn firsts(&self) -> impl Iterator<Item = u32> + '_ {
        self.rings
            .iter()
            .flat_map(|ring| ring.start..ring.end.saturating_sub(1))
    }

    /// The bands an edge reaches.
    fn span(&self, first: u32) -> std::ops::RangeInclusive<usize> {
        let (a, b) = self.edge(first);
        self.band(a.y.min(b.y))..=self.band(a.y.max(b.y))
    }

    /// The band a y between the lowest and the highest falls in. Never decreasing in y,
    /// which is what makes an edge's bands hold every y between its ends.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "y is at least the lowest, and the band is clamped to the last"
    )]
    fn band(&self, y: f64) -> usize {
        (((y - self.bottom) * self.scale) as usize).min(self.last)
    }

    /// The edge beginning at a position of `coords`.
    fn edge(&self, first: u32) -> (Coord<f64>, Coord<f64>) {
        let first = first as usize;
        (self.coords[first], self.coords[first + 1])
    }

    /// Whether a polygon holds the point: the point is inside its outline and in none of
    /// its holes, nor on any of their edges.
    fn contains(&self, at: Coord<f64>) -> bool {
        // Outside the span of every edge, every ring has the point outside.
        if !(self.bottom <= at.y && at.y <= self.top) {
            return false;
        }
        let band = self.band(at.y);
        let edges = &self.edges[self.starts[band] as usize..self.starts[band + 1] as usize];

        // The edges come ring by ring, and the rings polygon by polygon, outline first. A
        // ring with no edge here has the point outside.
        let mut polygon = None;
        let mut inside = false;
        let mut next = 0;
        while next < edges.len() {
            let ring = self.ring_of(edges[next]);
            let end = next + edges[next..].partition_point(|first| *first < ring.end);
            let position = position(edges[next..end].iter().map(|first| self.edge(*first)), at);
            next = end;

            if polygon != Some(ring.polygon) {
                if inside {
                    return true;
                }
                polygon = Some(ring.polygon);
                inside = false;
            }
            if ring.hole {
                inside &= position == Position::Outside;
            } else {
                inside = position == Position::Inside;
            }
        }
        inside
    }

    /// The ring an edge belongs to.
    fn ring_of(&self, first: u32) -> &Ring {
        &self.rings[self.rings.partition_point(|ring| ring.end <= first)]
    }
}

/// Where a point lies with respect to a ring.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    Inside,
    OnBoundary,
    Outside,
}

/// Where a point lies with respect to a ring, from the edges of it that can reach the point's
/// y: `geo::coordinate_position::coord_pos_relative_to_ring`, edge for edge, given only
/// those edges.
#[expect(
    clippy::float_cmp,
    reason = "geo's test compares exactly, and this one has to give geo's answer"
)]
fn position(edges: impl Iterator<Item = (Coord<f64>, Coord<f64>)>, at: Coord<f64>) -> Position {
    let orientation = <f64 as GeoNum>::Ker::orient2d;
    let between = |value: f64, a: f64, b: f64| {
        if a < b {
            value >= a && value <= b
        } else {
            value >= b && value <= a
        }
    };
    let mut winding = 0i64;
    for (start, end) in edges {
        if start.y <= at.y {
            if end.y >= at.y {
                let turn = orientation(start, end, at);
                if turn == Orientation::CounterClockwise && end.y != at.y {
                    winding += 1;
                } else if turn == Orientation::Collinear && between(at.x, start.x, end.x) {
                    return Position::OnBoundary;
                }
            }
        } else if end.y <= at.y {
            let turn = orientation(start, end, at);
            if turn == Orientation::Clockwise {
                winding -= 1;
            } else if turn == Orientation::Collinear && between(at.x, start.x, end.x) {
                return Position::OnBoundary;
            }
        }
    }
    if winding == 0 {
        Position::Outside
    } else {
        Position::Inside
    }
}

/// The regions of a join's probes that its last features asked about, for the next ones.
///
/// A join runs over its input in storage order, which keeps neighbours on the ground
/// together, so what one feature asks about the next one mostly asks about too. Regions
/// are kept by generation: one generation is what the features of one batch asked about,
/// and a region no feature of the current batch or the one before asked about is dropped.
/// What is kept is therefore what a few hundred neighbouring features touched, however
/// large the probe is, and a country's outline stays as long as the features stay in the
/// country.
#[derive(Default)]
pub(crate) struct Regions {
    current: HashMap<(usize, u64), Region>,
    previous: HashMap<(usize, u64), Region>,
}

impl Regions {
    /// The region of a feature of the probe at `probe`, decoded when it is not kept. A
    /// collection holds an identifier once, so the probe and the identifier name the shape.
    pub(crate) fn get(&mut self, probe: usize, feature: &FeatureRef<'_>) -> &Region {
        let key = (probe, feature.id());
        match self.current.entry(key) {
            Entry::Occupied(kept) => kept.into_mut(),
            Entry::Vacant(slot) => slot.insert(
                self.previous
                    .remove(&key)
                    .unwrap_or_else(|| Region::new(feature.geometry())),
            ),
        }
    }

    /// Starts a new generation: what the one before the current one held and the current
    /// one did not is dropped.
    pub(crate) fn age(&mut self) {
        self.previous = std::mem::take(&mut self.current);
    }
}

#[cfg(test)]
mod tests {
    use geo::{LineString, MultiPolygon, coord};

    use super::*;

    /// Numbers that look random and are the same on every run.
    struct Numbers(u64);

    impl Numbers {
        fn below(&mut self, bound: u32) -> f64 {
            // xorshift64
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            f64::from(u32::try_from(self.0 % u64::from(bound)).unwrap())
        }
    }

    /// A ring of vertices thrown on a small grid: it crosses itself, runs along itself, and
    /// has edges level and upright, so that a point of the grid is often on one of them.
    fn tangle(numbers: &mut Numbers, vertices: usize, size: u32) -> LineString<f64> {
        (0..vertices)
            .map(|_| coord! { x: numbers.below(size), y: numbers.below(size) })
            .collect()
    }

    /// Every point of the grid and every point halfway between, a little beyond it too.
    fn points(size: u32) -> impl Iterator<Item = Point<f64>> {
        let steps = 2 * i32::try_from(size).unwrap() + 4;
        (-2..=steps).flat_map(move |i| {
            (-2..=steps).map(move |j| Point::new(f64::from(i) / 2.0, f64::from(j) / 2.0))
        })
    }

    fn assert_as_geo(geometry: &Geometry<f64>, size: u32) {
        let region = Region::new(geometry.clone());
        assert!(matches!(region, Region::Banded(_)), "large enough to index");
        let mut held = 0;
        for at in points(size) {
            let expected = geometry.contains(&at);
            assert_eq!(region.contains(at), expected, "{at:?}");
            held += usize::from(expected);
        }
        assert!(held > 0, "some point is inside");
    }

    #[test]
    fn a_tangled_polygon_holds_what_geo_says_it_holds() {
        let mut numbers = Numbers(0x2545_f491_4f6c_dd1d);
        for _ in 0..20 {
            let outline = tangle(&mut numbers, 200, 40);
            let holes = vec![tangle(&mut numbers, 30, 40), tangle(&mut numbers, 30, 40)];
            assert_as_geo(&Polygon::new(outline, holes).into(), 40);
        }
    }

    #[test]
    fn overlapping_polygons_hold_what_geo_says_they_hold() {
        let mut numbers = Numbers(0x9e37_79b9_7f4a_7c15);
        for _ in 0..20 {
            let polygons = (0..4)
                .map(|_| {
                    Polygon::new(
                        tangle(&mut numbers, 40, 30),
                        vec![tangle(&mut numbers, 8, 30)],
                    )
                })
                .collect::<Vec<_>>();
            assert_as_geo(&MultiPolygon(polygons).into(), 30);
        }
    }

    #[test]
    fn a_point_on_an_edge_or_a_vertex_is_not_held() {
        // A square with a vertex at every unit of its sides, and a square hole likewise.
        let square = |low: i32, high: i32| -> LineString<f64> {
            let steps = (low..high).map(f64::from);
            let (low, high) = (f64::from(low), f64::from(high));
            let south = steps.clone().map(|x| coord! { x: x, y: low });
            let east = steps.clone().map(|y| coord! { x: high, y: y });
            let north = steps.clone().map(|x| coord! { x: low + high - x, y: high });
            let west = steps.map(|y| coord! { x: low, y: low + high - y });
            south.chain(east).chain(north).chain(west).collect()
        };
        let polygon = Polygon::new(square(0, 40), vec![square(10, 20)]);
        let region = Region::new(polygon.clone().into());
        assert!(!region.contains(Point::new(0.0, 7.0)));
        assert!(!region.contains(Point::new(15.0, 10.0)));
        assert!(!region.contains(Point::new(15.0, 15.0)));
        assert!(region.contains(Point::new(5.0, 5.0)));
        assert_as_geo(&polygon.into(), 40);
    }

    #[test]
    fn long_straight_edges_do_not_fill_every_band() {
        // A coast of a thousand short steps, closed by three long straight borders that
        // reach from its bottom to its top.
        let mut ring: Vec<Coord<f64>> = (0..1000)
            .map(|i| coord! { x: f64::from(i % 2), y: f64::from(i) })
            .collect();
        ring.extend([
            coord! { x: 50.0, y: 999.0 },
            coord! { x: 50.0, y: 0.0 },
            coord! { x: 25.0, y: 999.0 },
            coord! { x: 25.0, y: 0.0 },
        ]);
        let polygon = Polygon::new(LineString(ring), Vec::new());
        let Region::Banded(bands) = Region::new(polygon.clone().into()) else {
            panic!("large enough to index");
        };
        let edges = bands.coords.len() - 1;
        assert!(
            bands.edges.len() <= 3 * edges,
            "{} listed",
            bands.edges.len()
        );
        for at in points(1000).filter(|at| at.x() <= 60.0) {
            assert_eq!(bands.contains(at.0), polygon.contains(&at), "{at:?}");
        }
    }

    #[test]
    fn a_flat_area_holds_nothing() {
        let line: LineString<f64> = (0..100)
            .map(|x| coord! { x: f64::from(x), y: 3.0 })
            .collect();
        let polygon = Polygon::new(line, Vec::new());
        let region = Region::new(polygon.clone().into());
        for at in points(100) {
            assert_eq!(region.contains(at), polygon.contains(&at));
        }
    }

    #[test]
    fn small_shapes_and_lines_are_asked_as_geo_asks_them() {
        let small = Polygon::new(
            LineString::from(vec![(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)]),
            Vec::new(),
        );
        assert!(matches!(Region::new(small.into()), Region::Plain(_)));
        let line = LineString::from((0..100).map(|x| (f64::from(x), 0.0)).collect::<Vec<_>>());
        let region = Region::new(line.into());
        assert!(matches!(region, Region::Plain(_)));
        assert!(region.contains(Point::new(50.5, 0.0)));
    }
}
