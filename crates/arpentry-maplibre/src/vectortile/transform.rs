//! Moving geometries between the world and a tile.

use geo::{
    BoundingRect, Contains, Coord, Geometry, GeometryCollection, Intersects, LineString, MapCoords,
    MultiLineString, MultiPoint, MultiPolygon, Polygon, Rect,
};

/// Maps a geometry from the coordinates of the world into those of a tile: the envelope
/// onto `0..extent` both ways, with `y` growing downwards as it does on a screen.
#[must_use]
pub fn to_tile(geometry: &Geometry<f64>, envelope: Rect<f64>, extent: u32) -> Geometry<f64> {
    let extent = f64::from(extent);
    let (sx, sy) = (extent / envelope.width(), extent / envelope.height());
    geometry.map_coords(|c| Coord {
        x: (c.x - envelope.min().x) * sx,
        y: extent - (c.y - envelope.min().y) * sy,
    })
}

/// Maps a geometry from the coordinates of a tile back into those of the world: the
/// inverse of [`to_tile`].
#[must_use]
pub fn from_tile(geometry: &Geometry<f64>, envelope: Rect<f64>, extent: u32) -> Geometry<f64> {
    let extent = f64::from(extent);
    let (sx, sy) = (envelope.width() / extent, envelope.height() / extent);
    geometry.map_coords(|c| Coord {
        x: envelope.min().x + c.x * sx,
        y: envelope.min().y + (extent - c.y) * sy,
    })
}

/// The part of a geometry that falls within a tile and the border around it, or `None`
/// when nothing does.
///
/// A geometry entirely inside is returned as it is, which is the common case and costs a
/// bounding box. One that crosses the edge is cut against the window's four edges, a line
/// into the pieces that lie inside and a ring into the one ring that does, and points
/// outside are dropped.
///
/// This is a cut for drawing, not for storing. A ring that leaves the window and comes
/// back is not split into two: the two parts stay one ring, joined along the edge of the
/// window by a path of no width. The window is the tile with its border, so that path lies
/// past the tile's edge, where a reader draws nothing, and the fill inside the tile is the
/// same. What is gained is a cut that costs a pass over the vertices, against the
/// intersection of two polygons, which is most of what a tile used to cost. The clip in
/// the derive stage, whose pieces are stored and merged later, keeps proper polygons.
#[must_use]
pub fn clip(geometry: &Geometry<f64>, extent: u32, buffer: u32) -> Option<Geometry<f64>> {
    let (low, high) = (-f64::from(buffer), f64::from(extent) + f64::from(buffer));
    clip_within(
        geometry,
        Rect::new(Coord { x: low, y: low }, Coord { x: high, y: high }),
    )
}

/// The part of a geometry that falls within a window given in its own coordinates, as
/// [`clip`] cuts it. For a caller whose window is not the tile it is drawing: one that cuts
/// a piece out of a shallower tile before magnifying it, and so cuts fewer vertices than it
/// would after.
#[must_use]
pub fn clip_within(geometry: &Geometry<f64>, window: Rect<f64>) -> Option<Geometry<f64>> {
    let bounds = geometry.bounding_rect()?;
    if !window.intersects(&bounds) {
        return None;
    }
    if window.contains(&bounds) {
        return Some(geometry.clone());
    }
    match geometry {
        Geometry::Point(point) => window.contains(point).then(|| geometry.clone()),
        Geometry::MultiPoint(points) => {
            let inside: Vec<_> = points
                .iter()
                .filter(|point| window.contains(*point))
                .copied()
                .collect();
            (!inside.is_empty()).then(|| MultiPoint::new(inside).into())
        }
        Geometry::Line(line) => lines(window, &[LineString::from(*line)]),
        Geometry::LineString(line) => lines(window, std::slice::from_ref(line)),
        Geometry::MultiLineString(multi) => lines(window, &multi.0),
        Geometry::Polygon(polygon) => polygons(window, std::slice::from_ref(polygon)),
        Geometry::MultiPolygon(multi) => polygons(window, &multi.0),
        Geometry::Rect(rect) => polygons(window, &[rect.to_polygon()]),
        Geometry::Triangle(triangle) => polygons(window, &[triangle.to_polygon()]),
        Geometry::GeometryCollection(collection) => {
            let parts: Vec<_> = collection
                .iter()
                .filter_map(|part| clip_within(part, window))
                .collect();
            (!parts.is_empty()).then_some(Geometry::GeometryCollection(GeometryCollection(parts)))
        }
    }
}

/// The pieces of the lines inside the window, one geometry or none.
fn lines(window: Rect<f64>, lines: &[LineString<f64>]) -> Option<Geometry<f64>> {
    let mut pieces = Vec::new();
    for line in lines {
        clip_line(window, line, &mut pieces);
    }
    match pieces.len() {
        0 => None,
        1 => pieces.pop().map(Geometry::LineString),
        _ => Some(MultiLineString::new(pieces).into()),
    }
}

/// Cuts a line against the window, segment by segment, into the pieces that lie inside.
///
/// Each segment is cut by Liang and Barsky's parametric test. A segment that starts where
/// the previous one ended, inside, continues the piece being built; any other starts a new
/// one. An end that is not cut keeps its exact coordinates, so a line crossing between two
/// tiles is cut at the same point in both.
fn clip_line(window: Rect<f64>, line: &LineString<f64>, pieces: &mut Vec<LineString<f64>>) {
    let mut piece: Vec<Coord<f64>> = Vec::new();
    for pair in line.0.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let Some((t0, t1)) = clip_segment(window, a, b) else {
            flush(&mut piece, pieces);
            continue;
        };
        let along = |t: f64| Coord {
            x: a.x + t * (b.x - a.x),
            y: a.y + t * (b.y - a.y),
        };
        let (cut_start, cut_end) = (t0 > 0.0, t1 < 1.0);
        let start = if cut_start { along(t0) } else { a };
        let end = if cut_end { along(t1) } else { b };
        if start == end {
            // The segment only touches the window; nothing of it can be drawn.
            flush(&mut piece, pieces);
            continue;
        }
        if cut_start || piece.is_empty() {
            flush(&mut piece, pieces);
            piece.push(start);
        }
        piece.push(end);
        if cut_end {
            flush(&mut piece, pieces);
        }
    }
    flush(&mut piece, pieces);
}

fn flush(piece: &mut Vec<Coord<f64>>, pieces: &mut Vec<LineString<f64>>) {
    if piece.len() >= 2 {
        pieces.push(LineString::new(std::mem::take(piece)));
    } else {
        piece.clear();
    }
}

/// Where the segment from `a` to `b` lies inside the window, as the fractions of its
/// length at which it enters and leaves, or `None` when it misses the window.
fn clip_segment(window: Rect<f64>, a: Coord<f64>, b: Coord<f64>) -> Option<(f64, f64)> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let (mut t0, mut t1) = (0.0f64, 1.0f64);
    // For each edge, how fast the segment moves against it and how far it starts from it.
    let edges = [
        (-dx, a.x - window.min().x),
        (dx, window.max().x - a.x),
        (-dy, a.y - window.min().y),
        (dy, window.max().y - a.y),
    ];
    for (p, q) in edges {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let t = q / p;
            if p < 0.0 {
                if t > t1 {
                    return None;
                }
                t0 = t0.max(t);
            } else {
                if t < t0 {
                    return None;
                }
                t1 = t1.min(t);
            }
        }
    }
    Some((t0, t1))
}

/// The polygons cut to the window, one geometry or none.
fn polygons(window: Rect<f64>, polygons: &[Polygon<f64>]) -> Option<Geometry<f64>> {
    let mut kept: Vec<Polygon<f64>> = polygons
        .iter()
        .filter_map(|polygon| clip_polygon(window, polygon))
        .collect();
    match kept.len() {
        0 => None,
        1 => kept.pop().map(Geometry::Polygon),
        _ => Some(MultiPolygon::new(kept).into()),
    }
}

/// A polygon cut to the window: its outline cut, and each hole cut, the ones that fall
/// outside dropped. `None` when the outline falls outside, or when a hole is the whole
/// window, which leaves nothing to see.
fn clip_polygon(window: Rect<f64>, polygon: &Polygon<f64>) -> Option<Polygon<f64>> {
    let exterior = clip_ring(window, polygon.exterior())?;
    let mut interiors = Vec::new();
    for interior in polygon.interiors() {
        if let Some(hole) = clip_ring(window, interior) {
            if is_window(window, &hole) {
                return None;
            }
            interiors.push(hole);
        }
    }
    Some(Polygon::new(exterior, interiors))
}

/// A ring cut to the window by Sutherland and Hodgman's method: against each edge in
/// turn, keeping the vertices inside and the points where the ring crosses the edge.
/// `None` when nothing with an area is left. The winding is kept.
fn clip_ring(window: Rect<f64>, ring: &LineString<f64>) -> Option<LineString<f64>> {
    // The ring is closed by its last vertex repeating its first; the cut works on the
    // open sequence and closes what it keeps.
    let open = match ring.0.as_slice() {
        [] => return None,
        [rest @ .., last] if rest.first() == Some(last) => rest,
        all => all,
    };
    let mut kept: Vec<Coord<f64>> = open.to_vec();
    let mut next = Vec::with_capacity(kept.len() + 4);
    for edge in Edge::ALL {
        clip_against(window, edge, &kept, &mut next);
        std::mem::swap(&mut kept, &mut next);
        if kept.len() < 3 {
            return None;
        }
    }
    kept.dedup();
    if kept.len() > 1 && kept.first() == kept.last() {
        kept.pop();
    }
    if kept.len() < 3 {
        return None;
    }
    kept.push(kept[0]);
    (doubled_area(&kept) != 0.0).then(|| LineString::new(kept))
}

/// Whether a closed ring cut to the window is the whole window: it has the window's area,
/// which a ring inside the window can have no other way.
fn is_window(window: Rect<f64>, ring: &LineString<f64>) -> bool {
    doubled_area(&ring.0).abs() >= 2.0 * window.width() * window.height()
}

#[derive(Clone, Copy)]
enum Edge {
    Left,
    Right,
    Bottom,
    Top,
}

impl Edge {
    const ALL: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Bottom, Edge::Top];

    fn inside(self, window: Rect<f64>, c: Coord<f64>) -> bool {
        match self {
            Edge::Left => c.x >= window.min().x,
            Edge::Right => c.x <= window.max().x,
            Edge::Bottom => c.y >= window.min().y,
            Edge::Top => c.y <= window.max().y,
        }
    }

    /// Where the segment from `a` to `b` crosses the edge's line. The coordinate on the
    /// line is exact, so that a crossing lands on the window's edge and not beside it.
    fn cross(self, window: Rect<f64>, a: Coord<f64>, b: Coord<f64>) -> Coord<f64> {
        match self {
            Edge::Left | Edge::Right => {
                let x = if matches!(self, Edge::Left) {
                    window.min().x
                } else {
                    window.max().x
                };
                let t = (x - a.x) / (b.x - a.x);
                Coord {
                    x,
                    y: a.y + t * (b.y - a.y),
                }
            }
            Edge::Bottom | Edge::Top => {
                let y = if matches!(self, Edge::Bottom) {
                    window.min().y
                } else {
                    window.max().y
                };
                let t = (y - a.y) / (b.y - a.y);
                Coord {
                    x: a.x + t * (b.x - a.x),
                    y,
                }
            }
        }
    }
}

/// One pass of the ring against one edge, into `out`.
fn clip_against(window: Rect<f64>, edge: Edge, ring: &[Coord<f64>], out: &mut Vec<Coord<f64>>) {
    out.clear();
    let Some(&last) = ring.last() else {
        return;
    };
    let mut previous = last;
    let mut previous_inside = edge.inside(window, previous);
    for &current in ring {
        let current_inside = edge.inside(window, current);
        if current_inside {
            if !previous_inside {
                out.push(edge.cross(window, previous, current));
            }
            out.push(current);
        } else if previous_inside {
            out.push(edge.cross(window, previous, current));
        }
        previous = current;
        previous_inside = current_inside;
    }
}

/// Whether a polygon still encloses anything once its coordinates are rounded to the
/// integers a tile is written in.
///
/// A polygon reaches a tile through operations that work in real numbers -- tracing a
/// surface, clipping to a window, stretching a shallower tile -- and is written out in
/// integers. Any of them can leave a ring a fraction of a unit across, which rounding
/// flattens onto a single row or column, leaving a ring of zero area. Such a ring draws
/// nothing, and worse: a decoder tells a polygon's outline from its holes by the sign of
/// that area, so a feature whose outline has collapsed is read as a feature with no
/// outline at all. Dropping it costs nothing that could have been seen.
#[must_use]
pub fn drawable(polygon: &Polygon<f64>) -> bool {
    let rounded: Vec<Coord<f64>> = polygon
        .exterior()
        .0
        .iter()
        .map(|c| Coord {
            x: c.x.round(),
            y: c.y.round(),
        })
        .collect();
    doubled_area(&rounded) != 0.0
}

/// Whether a closed ring winds clockwise on the tile, by the sign of the area the
/// specification measures it with.
///
/// It is not the same question as which way a ring is wound geometrically: that answer is
/// only defined for a ring that does not touch itself, and rounding a traced contour onto
/// the tile grid regularly pinches one against itself, at which point the two disagree.
/// A decoder has nothing but these coordinates to judge by, so an encoder judges by the
/// same thing, or it writes an outline that is read back as a hole.
pub(super) fn clockwise(ring: &[Coord<f64>]) -> bool {
    // The origin of a tile is its top left corner, so a ring that is counter-clockwise by
    // the formula is clockwise on the screen.
    doubled_area(ring) > 0.0
}

/// Twice the signed area of a closed ring by the surveyor's formula.
fn doubled_area(ring: &[Coord<f64>]) -> f64 {
    ring.windows(2)
        .map(|pair| pair[0].x * pair[1].y - pair[1].x * pair[0].y)
        .sum()
}

#[cfg(test)]
mod tests {
    use geo::{Area, Point, line_string, polygon};

    use super::*;

    #[test]
    fn maps_the_world_onto_the_tile_and_back() {
        let envelope = Rect::new(Coord { x: 0.0, y: 0.0 }, Coord { x: 10.0, y: 10.0 });
        let triangle: Geometry<f64> =
            polygon![(x: 1.0, y: 1.0), (x: 5.0, y: 9.0), (x: 9.0, y: 1.0)].into();
        let on_tile = to_tile(&triangle, envelope, 100);
        assert_eq!(
            on_tile,
            polygon![(x: 10.0, y: 90.0), (x: 50.0, y: 10.0), (x: 90.0, y: 90.0)].into()
        );
        assert_eq!(from_tile(&on_tile, envelope, 100), triangle);
    }

    #[test]
    fn clips_to_the_tile_and_its_border() {
        let inside: Geometry<f64> = line_string![(x: 10.0, y: 10.0), (x: 20.0, y: 20.0)].into();
        assert_eq!(clip(&inside, 100, 10), Some(inside.clone()));

        let crossing: Geometry<f64> = line_string![(x: 50.0, y: 50.0), (x: 200.0, y: 50.0)].into();
        assert_eq!(
            clip(&crossing, 100, 10),
            Some(line_string![(x: 50.0, y: 50.0), (x: 110.0, y: 50.0)].into())
        );

        let outside: Geometry<f64> = Point::new(150.0, 150.0).into();
        assert_eq!(clip(&outside, 100, 10), None);

        let square: Geometry<f64> =
            polygon![(x: 50.0, y: 50.0), (x: 150.0, y: 50.0), (x: 150.0, y: 150.0), (x: 50.0, y: 150.0)]
                .into();
        let Some(Geometry::Polygon(clipped)) = clip(&square, 100, 0) else {
            panic!("the square crosses the tile")
        };
        assert!(clipped.bounding_rect().unwrap().max().x <= 100.0);
        assert!(clipped.bounding_rect().unwrap().min().x >= 50.0);
    }

    fn window(min: f64, max: f64) -> Rect<f64> {
        Rect::new(Coord { x: min, y: min }, Coord { x: max, y: max })
    }

    #[test]
    fn a_line_that_leaves_and_returns_is_cut_into_pieces() {
        let zigzag: Geometry<f64> = line_string![
            (x: 10.0, y: 10.0), (x: 150.0, y: 10.0), (x: 150.0, y: 50.0), (x: 10.0, y: 50.0)
        ]
        .into();
        let Some(Geometry::MultiLineString(pieces)) = clip(&zigzag, 100, 0) else {
            panic!("two pieces")
        };
        assert_eq!(
            pieces,
            MultiLineString::new(vec![
                line_string![(x: 10.0, y: 10.0), (x: 100.0, y: 10.0)],
                line_string![(x: 100.0, y: 50.0), (x: 10.0, y: 50.0)],
            ])
        );
        let touching: Geometry<f64> =
            line_string![(x: 100.0, y: -10.0), (x: 100.0, y: 110.0)].into();
        assert_eq!(
            clip(&touching, 100, 0),
            Some(line_string![(x: 100.0, y: 0.0), (x: 100.0, y: 100.0)].into()),
            "a line along the edge is kept"
        );
    }

    #[test]
    fn neighbouring_tiles_cut_a_line_at_the_same_point() {
        let line = line_string![(x: 3.0, y: 7.0), (x: 190.0, y: 61.0)];
        let Some(Geometry::LineString(left)) =
            clip_within(&line.clone().into(), window(0.0, 100.0))
        else {
            panic!("left piece")
        };
        let Some(Geometry::LineString(right)) = clip_within(
            &line.into(),
            Rect::new(Coord { x: 100.0, y: 0.0 }, Coord { x: 200.0, y: 100.0 }),
        ) else {
            panic!("right piece")
        };
        assert_eq!(left.0.last(), right.0.first());
        assert_eq!(left.0.last().map(|c| c.x), Some(100.0));
    }

    #[test]
    fn a_concave_ring_stays_one_ring_joined_along_the_edge() {
        // A U whose two arms reach past the right edge.
        let u: Geometry<f64> = polygon![
            (x: 10.0, y: 10.0), (x: 150.0, y: 10.0), (x: 150.0, y: 30.0), (x: 50.0, y: 30.0),
            (x: 50.0, y: 70.0), (x: 150.0, y: 70.0), (x: 150.0, y: 90.0), (x: 10.0, y: 90.0),
        ]
        .into();
        let Some(Geometry::Polygon(cut)) = clip(&u, 100, 0) else {
            panic!("one polygon")
        };
        let bounds = cut.bounding_rect().unwrap();
        assert_eq!((bounds.min().x, bounds.max().x), (10.0, 100.0));
        // The area inside the window: the base plus the two arms up to the edge.
        assert!((cut.unsigned_area() - (40.0 * 80.0 + 2.0 * 50.0 * 20.0)).abs() < 1e-9);
        assert_eq!(clockwise(&cut.exterior().0), clockwise(&polygon_ring(&u)));
    }

    fn polygon_ring(geometry: &Geometry<f64>) -> Vec<Coord<f64>> {
        match geometry {
            Geometry::Polygon(polygon) => polygon.exterior().0.clone(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn a_hole_across_the_edge_is_cut_with_the_outline() {
        let ring = |min: f64, max: f64| {
            LineString::from(vec![
                (min, min),
                (max, min),
                (max, max),
                (min, max),
                (min, min),
            ])
        };
        let donut: Geometry<f64> = Polygon::new(ring(-50.0, 150.0), vec![ring(50.0, 150.0)]).into();
        let Some(Geometry::Polygon(cut)) = clip(&donut, 100, 0) else {
            panic!("one polygon")
        };
        assert_eq!(cut.interiors().len(), 1);
        assert!((cut.unsigned_area() - (100.0 * 100.0 - 50.0 * 50.0)).abs() < 1e-9);

        let outside: Geometry<f64> =
            Polygon::new(ring(-50.0, 150.0), vec![ring(120.0, 140.0)]).into();
        let Some(Geometry::Polygon(cut)) = clip(&outside, 100, 0) else {
            panic!("one polygon")
        };
        assert!(
            cut.interiors().is_empty(),
            "a hole outside the window is dropped"
        );
    }

    #[test]
    fn a_ring_around_the_window_becomes_the_window() {
        let around: Geometry<f64> = polygon![
            (x: -500.0, y: -500.0), (x: 500.0, y: -500.0), (x: 500.0, y: 500.0), (x: -500.0, y: 500.0)
        ]
        .into();
        let Some(Geometry::Polygon(cut)) = clip(&around, 100, 10) else {
            panic!("the window")
        };
        assert_eq!(cut.exterior().0.len(), 5);
        assert_eq!(cut.bounding_rect().unwrap(), window(-10.0, 110.0));

        let hollow: Geometry<f64> = Polygon::new(
            polygon_ring(&around).into(),
            vec![LineString::from(vec![
                (-200.0, -200.0),
                (-200.0, 200.0),
                (200.0, 200.0),
                (200.0, -200.0),
                (-200.0, -200.0),
            ])],
        )
        .into();
        assert_eq!(clip(&hollow, 100, 10), None, "a hole over the whole window");
    }

    #[test]
    fn what_only_touches_the_window_is_dropped() {
        let beside: Geometry<f64> =
            polygon![(x: 100.0, y: 0.0), (x: 200.0, y: 0.0), (x: 200.0, y: 100.0), (x: 100.0, y: 100.0)]
                .into();
        assert_eq!(clip(&beside, 100, 0), None);
        let corner: Geometry<f64> = line_string![(x: 100.0, y: 150.0), (x: 150.0, y: 100.0)].into();
        assert_eq!(clip(&corner, 100, 0), None);
    }

    #[test]
    fn a_polygon_that_rounds_flat_is_not_drawable() {
        assert!(drawable(
            &polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.1), (x: 10.0, y: 10.0)]
        ));
        assert!(!drawable(
            &polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.1), (x: 20.0, y: 0.2)]
        ));
    }
}
