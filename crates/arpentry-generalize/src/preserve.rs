//! Dropping vertices without letting the shapes cross.
//!
//! Ported from `TopologyPreservingSimplifier.java` of
//! [JTS](https://github.com/locationtech/jts) 1.20 (EPL-2.0 or EDL-1.0, taken under EDL-1.0),
//! which is what `ST_SimplifyPreserveTopology` runs. The algorithm is JTS's, in this crate's
//! own terms.
//!
//! Douglas-Peucker asks one question of a vertex: how far is it from the line that would
//! replace it. That question is local, so nothing stops the replacement from crossing
//! another part of the same ring, or another ring beside it. This asks a second question --
//! does the replacement run into anything -- and keeps the vertex when it does.
//!
//! Every line of the geometry is simplified against **two indexes of segments**: the
//! segments the input still has, and the segments the output has taken so far. A section is
//! flattened only when the segment replacing it meets neither, and only when it does not
//! change which side of it another component lies on. So the pieces of one shape stay in
//! the same arrangement they were drawn in, however far the tolerance is pushed.
//!
//! What it does not do is keep a shape from getting thinner: two sides of a channel may each
//! move by the tolerance towards the other without ever crossing. Narrowness is the
//! caller's business, and [`simplify`](crate::simplify()) says the same.

use arpentry_index::{RTree, Rect};
use geo::algorithm::kernels::{Kernel, Orientation, RobustKernel};
use geo::line_intersection::{LineIntersection, line_intersection};
use geo::{
    Coord, Distance, Euclidean, Geometry, GeometryCollection, Line, LineString, MultiLineString,
    MultiPolygon, Polygon,
};

/// The geometry with the vertices a reader could not see dropped, and none of the crossings
/// that dropping them could have made.
///
/// A tolerance of zero or less returns the geometry as it stands. Points and multipoints
/// pass through, as does a [`Geometry::Line`], which has nothing to drop.
///
/// A ring keeps at least four positions and a line at least two, so what comes out is the
/// same kind of thing that went in: unlike [`simplify`](crate::simplify()), nothing collapses
/// and nothing is dropped, and a caller that wants small shapes gone measures them itself.
#[must_use]
pub fn simplify_preserving(geometry: &Geometry<f64>, tolerance: f64) -> Geometry<f64> {
    if tolerance <= 0.0 {
        return geometry.clone();
    }
    let mut lines = Vec::new();
    collect(geometry, &mut lines);
    if lines.is_empty() {
        return geometry.clone();
    }
    simplify_lines(&mut lines, tolerance);
    let mut next = 0;
    rebuild(geometry, &lines, &mut next)
}

/// One line of the geometry, as it entered and as it is being rebuilt.
///
/// `id` stands for the identity JTS gets from the parent `LineString` object: it says which
/// segments of the input index belong to the line being simplified, which are the ones a
/// section is allowed to run into.
struct Tagged {
    id: usize,
    points: Vec<Coord<f64>>,
    /// The fewest positions the result may have: four for anything closed, two otherwise.
    minimum: usize,
    /// Whether the line bounds an area, and so may also lose the vertex it starts at.
    ring: bool,
    /// The segments taken so far, in order.
    result: Vec<Segment>,
}

impl Tagged {
    fn segment(&self, index: usize) -> Segment {
        Segment {
            a: self.points[index],
            b: self.points[index + 1],
            tag: Some((self.id, index)),
        }
    }

    /// The positions the result has, which is one more than its segments while it has any.
    fn result_size(&self) -> usize {
        if self.result.is_empty() {
            0
        } else {
            self.result.len() + 1
        }
    }

    /// The point that stands for the line when another line asks which side of itself this
    /// one lies on. The second position, as JTS takes it: the first is shared with whatever
    /// the line closes onto.
    fn component_point(&self) -> Coord<f64> {
        self.points[1]
    }

    /// The result as positions: the start of every segment, then the end of the last.
    fn coordinates(&self) -> Vec<Coord<f64>> {
        let mut points: Vec<Coord<f64>> = self.result.iter().map(|segment| segment.a).collect();
        if let Some(last) = self.result.last() {
            points.push(last.b);
        }
        points
    }

    /// Drops the position the ring starts at, joining its last segment to its second: the
    /// start of a ring is a vertex like any other, and only the order the sections were
    /// walked in left it standing.
    fn remove_ring_endpoint(&mut self) -> Segment {
        let last = self.result[self.result.len() - 1];
        self.result[0].a = last.a;
        let first = self.result[0];
        self.result.pop();
        first
    }
}

/// A segment of the input or of the output.
///
/// Two segments are the same when they run between the same positions in the same
/// direction, whatever line they came from. That is how JTS compares them, and the ring
/// endpoint pass relies on it: it takes segments out of the output index that went in
/// carrying the tag of an input line.
#[derive(Clone, Copy, Debug)]
struct Segment {
    a: Coord<f64>,
    b: Coord<f64>,
    /// The line it belongs to and its place in it, or `None` once simplification made it.
    tag: Option<(usize, usize)>,
}

impl PartialEq for Segment {
    fn eq(&self, other: &Self) -> bool {
        self.a == other.a && self.b == other.b
    }
}

impl Segment {
    fn line(self) -> Line<f64> {
        Line::new(self.a, self.b)
    }

    fn envelope(self) -> Rect {
        Rect::new(
            [self.a.x.min(self.b.x), self.a.y.min(self.b.y)],
            [self.a.x.max(self.b.x), self.a.y.max(self.b.y)],
        )
    }

    /// The distance from a position to the segment, which is what a tolerance is measured
    /// against.
    fn distance(self, point: Coord<f64>) -> f64 {
        Euclidean.distance(point, &self.line())
    }
}

/// The segments of one stage, searchable by the box a segment covers.
struct Index {
    tree: RTree<Segment>,
}

impl Index {
    fn new() -> Self {
        Self { tree: RTree::new() }
    }

    fn add(&mut self, segment: Segment) {
        self.tree.insert(segment.envelope(), segment);
    }

    fn remove(&mut self, segment: Segment) {
        self.tree.remove(segment.envelope(), &segment);
    }

    /// The segments whose box meets this one: a superset of what it can run into.
    fn query(&self, segment: Segment) -> Vec<Segment> {
        self.tree
            .search(segment.envelope())
            .map(|(_, found)| *found)
            .collect()
    }
}

/// What every section of every line is simplified against.
struct Stage<'a> {
    input: &'a mut Index,
    output: &'a mut Index,
    /// One point per line, to test whether flattening moved a line to the other side.
    components: &'a [(usize, Coord<f64>)],
}

/// Simplifies every line against the segments of all of them, as one drawing.
fn simplify_lines(lines: &mut [Tagged], tolerance: f64) {
    let mut input = Index::new();
    for line in lines.iter() {
        for index in 0..line.points.len() - 1 {
            input.add(line.segment(index));
        }
    }
    let mut output = Index::new();
    let components: Vec<(usize, Coord<f64>)> = lines
        .iter()
        .map(|line| (line.id, line.component_point()))
        .collect();
    for line in lines.iter_mut() {
        let mut stage = Stage {
            input: &mut input,
            output: &mut output,
            components: &components,
        };
        let last = line.points.len() - 1;
        simplify_section(line, 0, last, 0, tolerance, &mut stage);
        if line.ring && closed(&line.points) {
            simplify_ring_endpoint(line, tolerance, &mut stage);
        }
    }
}

/// Takes the section between two positions as one segment where it can, and splits it at
/// the vertex furthest from that segment where it cannot.
fn simplify_section(
    line: &mut Tagged,
    i: usize,
    j: usize,
    depth: usize,
    tolerance: f64,
    stage: &mut Stage<'_>,
) {
    let depth = depth + 1;
    if i + 1 == j {
        line.result.push(line.segment(i));
        return;
    }
    // The result may still be shorter than the least a line of this kind may be, and the
    // sections left to walk may not be enough to make it up. Then this one is not flattened,
    // whatever it looks like.
    let mut flattenable = true;
    if line.result_size() < line.minimum && depth + 1 < line.minimum {
        flattenable = false;
    }
    let (furthest, distance) = find_furthest_point(&line.points, i, j);
    if distance > tolerance {
        flattenable = false;
    }
    if flattenable {
        let candidate = Segment {
            a: line.points[i],
            b: line.points[j],
            tag: None,
        };
        flattenable = is_topology_valid(line, i, j, candidate, stage);
    }
    if flattenable {
        let flattened = flatten(line, i, j, stage);
        line.result.push(flattened);
        return;
    }
    simplify_section(line, i, furthest, depth, tolerance, stage);
    simplify_section(line, furthest, j, depth, tolerance, stage);
}

/// Joins the last segment of a ring to its first, which drops the position the ring was
/// walked from. Only a ring that has more than its least number of positions can spare it.
fn simplify_ring_endpoint(line: &mut Tagged, tolerance: f64, stage: &mut Stage<'_>) {
    if line.result_size() <= line.minimum {
        return;
    }
    let first = line.result[0];
    let last = line.result[line.result.len() - 1];
    let joined = Segment {
        a: last.a,
        b: first.b,
        tag: None,
    };
    let corner = first.a;
    if joined.distance(corner) > tolerance {
        return;
    }
    if !is_endpoint_topology_valid(line, first, last, joined, stage) {
        return;
    }
    stage.input.remove(first);
    stage.input.remove(last);
    stage.output.remove(first);
    stage.output.remove(last);
    let joined = line.remove_ring_endpoint();
    stage.output.add(joined);
}

/// The vertex of a section furthest from the segment that would replace it, and how far it
/// is. The distance is negative when the section has no vertex between its ends.
fn find_furthest_point(points: &[Coord<f64>], i: usize, j: usize) -> (usize, f64) {
    let segment = Segment {
        a: points[i],
        b: points[j],
        tag: None,
    };
    let mut furthest = i;
    let mut distance = -1.0;
    for (index, point) in points.iter().enumerate().take(j).skip(i + 1) {
        let candidate = segment.distance(*point);
        if candidate > distance {
            distance = candidate;
            furthest = index;
        }
    }
    (furthest, distance)
}

/// Replaces a section with one segment: the output takes it, and the input gives up what it
/// covered, so that neither index holds a segment the drawing no longer has.
fn flatten(line: &Tagged, i: usize, j: usize, stage: &mut Stage<'_>) -> Segment {
    let flattened = Segment {
        a: line.points[i],
        b: line.points[j],
        tag: None,
    };
    stage.output.add(flattened);
    for index in i..j {
        stage.input.remove(line.segment(index));
    }
    flattened
}

/// Whether a section may be replaced by a segment: it must run into nothing already drawn,
/// nothing still to be drawn other than the section itself, and must leave every other line
/// on the side of it that it was on.
fn is_topology_valid(
    line: &Tagged,
    i: usize,
    j: usize,
    candidate: Segment,
    stage: &Stage<'_>,
) -> bool {
    if has_output_intersection(candidate, stage) {
        return false;
    }
    if has_input_intersection(Some((line, i, j)), candidate, stage) {
        return false;
    }
    !has_jump(line, i, j, candidate, stage)
}

/// As [`is_topology_valid`], for the segment that closes a ring. A corner that was already
/// straight is dropped without asking: removing it changes nothing.
fn is_endpoint_topology_valid(
    line: &Tagged,
    first: Segment,
    last: Segment,
    joined: Segment,
    stage: &Stage<'_>,
) -> bool {
    if RobustKernel::orient2d(joined.a, joined.b, first.a) == Orientation::Collinear {
        return true;
    }
    if has_output_intersection(joined, stage) {
        return false;
    }
    if has_input_intersection(None, joined, stage) {
        return false;
    }
    !has_endpoint_jump(line, first, last, joined, stage)
}

fn has_output_intersection(candidate: Segment, stage: &Stage<'_>) -> bool {
    stage
        .output
        .query(candidate)
        .into_iter()
        .any(|segment| has_invalid_intersection(segment, candidate))
}

/// Whether the candidate runs into a segment the input still holds. The segments of the
/// section it replaces are its own and do not count; every other segment does, including
/// the rest of the same line.
fn has_input_intersection(
    section: Option<(&Tagged, usize, usize)>,
    candidate: Segment,
    stage: &Stage<'_>,
) -> bool {
    for segment in stage.input.query(candidate) {
        if !has_invalid_intersection(segment, candidate) {
            continue;
        }
        let own = section.is_some_and(|(line, i, j)| is_in_line_section(line, i, j, segment));
        if !own {
            return true;
        }
    }
    false
}

/// Whether a segment of the input is one of those the section covers. A section may run
/// past the position a ring starts at, and then it holds the indexes outside `[start, end)`
/// rather than inside it.
fn is_in_line_section(line: &Tagged, start: usize, end: usize, segment: Segment) -> bool {
    let Some((id, index)) = segment.tag else {
        return false;
    };
    if id != line.id {
        return false;
    }
    if start <= end {
        index >= start && index < end
    } else {
        index >= start || index <= end
    }
}

/// Whether two segments meet anywhere but at a shared end: the same segment twice, a
/// crossing, or a touch that lands inside one of them.
fn has_invalid_intersection(a: Segment, b: Segment) -> bool {
    if a == b {
        return true;
    }
    let Some(intersection) = line_intersection(a.line(), b.line()) else {
        return false;
    };
    let points = match intersection {
        LineIntersection::SinglePoint { intersection, .. } => vec![intersection],
        LineIntersection::Collinear { intersection } => vec![intersection.start, intersection.end],
    };
    let inside = |segment: Segment| {
        points
            .iter()
            .any(|point| *point != segment.a && *point != segment.b)
    };
    inside(a) || inside(b)
}

/// Whether replacing a section would move another line from one side of this one to the
/// other. Only the lines whose point lies within the section's box can be affected.
fn has_jump(line: &Tagged, i: usize, j: usize, candidate: Segment, stage: &Stage<'_>) -> bool {
    let bounds = section_envelope(&line.points, i, j);
    stage
        .components
        .iter()
        .filter(|(id, _)| *id != line.id)
        .any(|(_, point)| {
            covers(bounds, *point)
                && crossings_of_section(*point, &line.points, i, j) % 2
                    != crossings_of_segment(*point, candidate) % 2
        })
}

/// As [`has_jump`], for the pair of segments the ring endpoint pass replaces.
fn has_endpoint_jump(
    line: &Tagged,
    first: Segment,
    last: Segment,
    joined: Segment,
    stage: &Stage<'_>,
) -> bool {
    let mut bounds = first.envelope();
    bounds.expand(last.envelope());
    stage
        .components
        .iter()
        .filter(|(id, _)| *id != line.id)
        .any(|(_, point)| {
            covers(bounds, *point)
                && (crossings_of_segment(*point, first) + crossings_of_segment(*point, last)) % 2
                    != crossings_of_segment(*point, joined) % 2
        })
}

fn section_envelope(points: &[Coord<f64>], i: usize, j: usize) -> Rect {
    let mut bounds = Rect::point([points[i].x, points[i].y]);
    for point in &points[i..=j] {
        bounds.expand(Rect::point([point.x, point.y]));
    }
    bounds
}

fn covers(bounds: Rect, point: Coord<f64>) -> bool {
    bounds.min[0] <= point.x
        && point.x <= bounds.max[0]
        && bounds.min[1] <= point.y
        && point.y <= bounds.max[1]
}

fn crossings_of_section(point: Coord<f64>, points: &[Coord<f64>], i: usize, j: usize) -> usize {
    let mut crossings = 0;
    for index in i..j {
        crossings += crossing(point, points[index], points[index + 1]);
    }
    crossings
}

fn crossings_of_segment(point: Coord<f64>, segment: Segment) -> usize {
    crossing(point, segment.a, segment.b)
}

/// Whether a ray running east from a point crosses one segment, as a count of zero or one.
///
/// The rule is the one a point-in-ring test counts with: a segment is crossed when it
/// straddles the ray's line, taking the lower end as inside and the upper as outside so
/// that a vertex on the ray is counted once rather than twice. A segment that lies on the
/// ray, or that ends at the point, crosses nothing.
#[expect(
    clippy::float_cmp,
    reason = "the cases a ray crossing counter singles out -- the segment ending at the point, \
              and the segment lying along the ray -- are exact positions, as they are in the \
              algorithm this follows. A margin here would count a crossing on one side of a \
              shape and not the other, and the parity is the whole answer."
)]
fn crossing(point: Coord<f64>, a: Coord<f64>, b: Coord<f64>) -> usize {
    if a.x < point.x && b.x < point.x {
        return 0;
    }
    if point.x == b.x && point.y == b.y {
        return 0;
    }
    if a.y == point.y && b.y == point.y {
        return 0;
    }
    let straddles = (a.y > point.y && b.y <= point.y) || (b.y > point.y && a.y <= point.y);
    if !straddles {
        return 0;
    }
    let mut orientation = RobustKernel::orient2d(a, b, point);
    if b.y < a.y {
        orientation = match orientation {
            Orientation::CounterClockwise => Orientation::Clockwise,
            Orientation::Clockwise => Orientation::CounterClockwise,
            Orientation::Collinear => Orientation::Collinear,
        };
    }
    usize::from(orientation == Orientation::CounterClockwise)
}

/// Whether a line's positions close on themselves, which is what lets a ring lose the one it
/// starts at.
fn closed(points: &[Coord<f64>]) -> bool {
    points.len() >= 4 && points[0] == points[points.len() - 1]
}

/// The lines of a geometry, in the order [`rebuild`] puts them back.
fn collect(geometry: &Geometry<f64>, lines: &mut Vec<Tagged>) {
    match geometry {
        Geometry::LineString(line) => push(line, false, lines),
        Geometry::MultiLineString(many) => {
            for line in &many.0 {
                push(line, false, lines);
            }
        }
        Geometry::Polygon(polygon) => push_polygon(polygon, lines),
        Geometry::MultiPolygon(many) => {
            for polygon in &many.0 {
                push_polygon(polygon, lines);
            }
        }
        Geometry::Rect(rect) => push_polygon(&rect.to_polygon(), lines),
        Geometry::Triangle(triangle) => push_polygon(&triangle.to_polygon(), lines),
        Geometry::GeometryCollection(members) => {
            for member in &members.0 {
                collect(member, lines);
            }
        }
        Geometry::Point(_) | Geometry::MultiPoint(_) | Geometry::Line(_) => {}
    }
}

fn push_polygon(polygon: &Polygon<f64>, lines: &mut Vec<Tagged>) {
    push(polygon.exterior(), true, lines);
    for interior in polygon.interiors() {
        push(interior, true, lines);
    }
}

/// Registers a line, unless it is too short to simplify: two positions for a line, four for
/// anything closed. [`usable`] decides the same for [`rebuild`], so the two stay in step.
fn push(line: &LineString<f64>, ring: bool, lines: &mut Vec<Tagged>) {
    if !usable(line, ring) {
        return;
    }
    let minimum = if ring || line.is_closed() { 4 } else { 2 };
    lines.push(Tagged {
        id: lines.len(),
        points: line.0.clone(),
        minimum,
        ring,
        result: Vec::new(),
    });
}

fn usable(line: &LineString<f64>, ring: bool) -> bool {
    if ring {
        line.0.len() >= 4
    } else {
        line.0.len() >= 2
    }
}

/// The geometry with each of its lines replaced by what it simplified to.
fn rebuild(geometry: &Geometry<f64>, lines: &[Tagged], next: &mut usize) -> Geometry<f64> {
    match geometry {
        Geometry::LineString(line) => Geometry::LineString(taken(line, false, lines, next)),
        Geometry::MultiLineString(many) => Geometry::MultiLineString(MultiLineString::new(
            many.0
                .iter()
                .map(|line| taken(line, false, lines, next))
                .collect(),
        )),
        Geometry::Polygon(polygon) => Geometry::Polygon(rebuilt_polygon(polygon, lines, next)),
        Geometry::MultiPolygon(many) => Geometry::MultiPolygon(MultiPolygon::new(
            many.0
                .iter()
                .map(|polygon| rebuilt_polygon(polygon, lines, next))
                .collect(),
        )),
        Geometry::Rect(rect) => Geometry::Polygon(rebuilt_polygon(&rect.to_polygon(), lines, next)),
        Geometry::Triangle(triangle) => {
            Geometry::Polygon(rebuilt_polygon(&triangle.to_polygon(), lines, next))
        }
        Geometry::GeometryCollection(members) => Geometry::GeometryCollection(GeometryCollection(
            members
                .0
                .iter()
                .map(|member| rebuild(member, lines, next))
                .collect(),
        )),
        other => other.clone(),
    }
}

fn rebuilt_polygon(polygon: &Polygon<f64>, lines: &[Tagged], next: &mut usize) -> Polygon<f64> {
    let exterior = taken(polygon.exterior(), true, lines, next);
    let interiors = polygon
        .interiors()
        .iter()
        .map(|interior| taken(interior, true, lines, next))
        .collect();
    Polygon::new(exterior, interiors)
}

/// The next simplified line, or the line as it was when it was too short to register.
fn taken(
    line: &LineString<f64>,
    ring: bool,
    lines: &[Tagged],
    next: &mut usize,
) -> LineString<f64> {
    if !usable(line, ring) {
        return line.clone();
    }
    let taken = &lines[*next];
    *next += 1;
    LineString::new(taken.coordinates())
}

#[cfg(test)]
mod tests {
    use geo::{line_string, polygon};

    use super::*;

    fn line_of(geometry: &Geometry<f64>) -> Vec<(f64, f64)> {
        let Geometry::LineString(line) = geometry else {
            panic!("a line")
        };
        line.0.iter().map(|c| (c.x, c.y)).collect()
    }

    #[test]
    fn drops_the_vertices_within_the_tolerance() {
        let line: Geometry<f64> = line_string![
            (x: 0.0, y: 0.0),
            (x: 5.0, y: 0.1),
            (x: 10.0, y: 0.0),
            (x: 10.0, y: 10.0),
        ]
        .into();
        assert_eq!(
            line_of(&simplify_preserving(&line, 1.0)),
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]
        );
    }

    #[test]
    fn keeps_a_vertex_whose_removal_would_cross_another_line() {
        // The bump on the lower line is within the tolerance, but flattening it would run
        // through the bar sitting just underneath it.
        let bumped = line_string![
            (x: 0.0, y: 0.0),
            (x: 5.0, y: -1.0),
            (x: 10.0, y: 0.0),
        ];
        let bar = line_string![(x: 4.0, y: -0.5), (x: 6.0, y: -0.5)];
        let together: Geometry<f64> =
            MultiLineString::new(vec![bumped.clone(), bar.clone()]).into();
        let Geometry::MultiLineString(kept) = simplify_preserving(&together, 5.0) else {
            panic!("two lines")
        };
        assert_eq!(
            kept.0[0].0.len(),
            3,
            "the bump stays: flattening it crosses"
        );

        // On its own, with nothing in the way, the same bump goes.
        let alone: Geometry<f64> = bumped.into();
        assert_eq!(line_of(&simplify_preserving(&alone, 5.0)).len(), 2);
    }

    #[test]
    fn a_ring_keeps_enough_positions_to_stay_a_ring() {
        let square: Geometry<f64> =
            polygon![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 10.0, y: 10.0), (x: 0.0, y: 10.0)]
                .into();
        let Geometry::Polygon(kept) = simplify_preserving(&square, 1000.0) else {
            panic!("a polygon")
        };
        assert!(
            kept.exterior().0.len() >= 4,
            "a ring never falls below four positions, whatever the tolerance"
        );
        assert!(kept.exterior().is_closed());
    }

    #[test]
    fn a_hole_stays_inside_its_shell() {
        let with_hole = polygon!(
            exterior: [(x: 0.0, y: 0.0), (x: 100.0, y: 0.0), (x: 100.0, y: 100.0), (x: 0.0, y: 100.0)],
            interiors: [[
                (x: 10.0, y: 10.0), (x: 90.0, y: 12.0), (x: 90.0, y: 90.0), (x: 10.0, y: 90.0),
            ]],
        );
        let Geometry::Polygon(kept) = simplify_preserving(&with_hole.into(), 5.0) else {
            panic!("a polygon")
        };
        assert_eq!(kept.interiors().len(), 1, "the hole is still there");
        assert!(kept.interiors()[0].is_closed());
    }

    #[test]
    fn a_tolerance_of_zero_changes_nothing() {
        let line: Geometry<f64> =
            line_string![(x: 0.0, y: 0.0), (x: 1.0, y: 0.01), (x: 2.0, y: 0.0)].into();
        assert_eq!(simplify_preserving(&line, 0.0), line);
    }

    #[test]
    fn points_pass_through() {
        let point: Geometry<f64> = geo::point!(x: 1.0, y: 2.0).into();
        assert_eq!(simplify_preserving(&point, 10.0), point);
    }

    /// Rings inside one another, each a wobbling circle a little wider than the last, and the
    /// edges of all of them after a tolerance several times what is between them.
    fn nested(seed: u64, tolerance: f64) -> (Vec<LineString<f64>>, Vec<LineString<f64>>) {
        let mut state = seed;
        let mut unit = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            f64::from(u32::try_from(state >> 32).unwrap()) / f64::from(u32::MAX)
        };
        let rings: Vec<LineString<f64>> = (0..12)
            .map(|ring| {
                let mut points: Vec<Coord<f64>> = (0..90)
                    .map(|step| {
                        let angle = f64::from(step) / 90.0 * std::f64::consts::TAU;
                        let bay = 8.0 * (3.0 * angle).sin();
                        let radius = 50.0 + bay + f64::from(ring) + 0.45 * unit();
                        Coord {
                            x: radius * angle.cos(),
                            y: radius * angle.sin(),
                        }
                    })
                    .collect();
                points.push(points[0]);
                LineString::new(points)
            })
            .collect();
        let shapes = rings.iter().map(|ring| Polygon::new(ring.clone(), vec![]));
        let drawing = Geometry::GeometryCollection(shapes.map(Geometry::Polygon).collect());
        let Geometry::GeometryCollection(kept) = simplify_preserving(&drawing, tolerance) else {
            panic!("a collection")
        };
        let kept = kept.into_iter().map(|shape| match shape {
            Geometry::Polygon(shape) => shape.exterior().clone(),
            _ => panic!("a polygon"),
        });
        (rings, kept.collect())
    }

    #[test]
    fn nothing_crosses_whatever_the_tolerance() {
        for (seed, tolerance) in [(1, 0.3), (2, 1.0), (3, 4.0), (4, 30.0), (5, 1000.0)] {
            let (given, kept) = nested(seed, tolerance);
            let count = |rings: &[LineString<f64>]| rings.iter().map(|r| r.0.len()).sum::<usize>();
            assert!(count(&kept) < count(&given), "tolerance {tolerance}");
            let edges: Vec<(usize, geo::Line<f64>)> = kept
                .iter()
                .enumerate()
                .flat_map(|(ring, line)| line.lines().map(move |edge| (ring, edge)))
                .collect();
            for (at, (ring, edge)) in edges.iter().enumerate() {
                for (other, against) in &edges[at + 1..] {
                    let meet = geo::line_intersection::line_intersection(*edge, *against);
                    let joined = ring == other
                        && [edge.start, edge.end]
                            .iter()
                            .any(|end| *end == against.start || *end == against.end);
                    assert!(
                        meet.is_none() || joined,
                        "tolerance {tolerance}: {edge:?} meets {against:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn no_vertex_given_is_farther_than_the_tolerance_from_what_is_kept() {
        for tolerance in [0.2, 1.0, 5.0] {
            let (given, kept) = nested(7, tolerance);
            for (given, kept) in given.iter().zip(&kept) {
                for point in given.points() {
                    let off = kept
                        .lines()
                        .map(|edge| Euclidean.distance(&point, &edge))
                        .fold(f64::INFINITY, f64::min);
                    assert!(off <= tolerance + 1e-9, "{off} past {tolerance}");
                }
            }
        }
    }

    #[test]
    fn an_island_stays_on_its_side_of_a_line() {
        let shore = line_string![(x: 0.0, y: 0.0), (x: 5.0, y: 3.0), (x: 10.0, y: 0.0)];
        let island = polygon![(x: 4.9, y: 1.0), (x: 5.1, y: 1.0), (x: 5.0, y: 1.2)];
        let drawing = Geometry::GeometryCollection(GeometryCollection(vec![
            shore.clone().into(),
            island.into(),
        ]));
        let Geometry::GeometryCollection(kept) = simplify_preserving(&drawing, 50.0) else {
            panic!("a collection")
        };
        assert_eq!(kept.0[0], shore.into());
    }

    #[test]
    fn a_line_does_not_fall_onto_one_that_joins_its_ends() {
        let arch = line_string![(x: 0.0, y: 0.0), (x: 5.0, y: 1.0), (x: 10.0, y: 0.0)];
        let chord = line_string![(x: 0.0, y: 0.0), (x: 10.0, y: 0.0)];
        // Seen from a vertex that is not an end, as the chord of a longer line.
        let longer = line_string![
            (x: -5.0, y: -5.0), (x: 0.0, y: 0.0), (x: 10.0, y: 0.0), (x: 15.0, y: -5.0),
        ];
        for other in [chord, longer] {
            let drawing = MultiLineString::new(vec![arch.clone(), other]).into();
            let Geometry::MultiLineString(kept) = simplify_preserving(&drawing, 2.0) else {
                panic!("two lines")
            };
            assert_eq!(kept.0[0], arch);
        }
    }

    #[test]
    fn what_has_nothing_to_drop_comes_back() {
        for line in [
            line_string![],
            line_string![(x: 1.0, y: 1.0)],
            line_string![(x: 1.0, y: 1.0), (x: 1.0, y: 1.0)],
        ] {
            let ring: Geometry<f64> = Polygon::new(line.clone(), vec![]).into();
            let line: Geometry<f64> = line.into();
            assert_eq!(simplify_preserving(&line, 5.0), line);
            assert_eq!(simplify_preserving(&ring, 5.0), ring);
        }
    }

    /// As many positions as an export simplifies in one piece, all on one line: the order
    /// vertices of equal cost go in decides whether this ends.
    #[test]
    fn a_long_straight_line_is_not_eaten_from_one_end() {
        let line: Geometry<f64> = (0..200_000)
            .map(|step| Coord {
                x: f64::from(step),
                y: 0.0,
            })
            .collect::<LineString<f64>>()
            .into();
        assert_eq!(line_of(&simplify_preserving(&line, 1.0)).len(), 2);
    }
}
