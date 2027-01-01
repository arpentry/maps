//! Assembling the multipolygon of a relation.
//!
//! A relation only names the ways it is made of, so the rings have to be rebuilt from the
//! nodes recorded earlier in the file, and a ring is often split across several ways that
//! close only once merged.
//!
//! Ported from `RelationGeometryBuilder.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::collections::HashMap;

use geo::algorithm::bool_ops::{BooleanOps, FillRule, OpType};
use geo::{Contains, LineString, MultiPolygon, Polygon};

use super::{Store, is_ring, line_string};
use crate::model::{Coord, MemberKind, Relation, Tags};

/// Whether the relation describes an area.
///
/// Only multipolygons and boundaries do: a boundary is an administrative area whose rings
/// are shared with its neighbours, and the other relation types -- routes, turn restrictions
/// -- have no single shape. Coastline relations are excluded because the coastline of a
/// landmass is too large to assemble in memory.
pub(super) fn is_area(tags: &Tags) -> bool {
    if tags.get("natural") == Some("coastline") {
        return false;
    }
    matches!(tags.get("type"), Some("multipolygon" | "boundary"))
}

/// Builds the multipolygon of a relation, empty if its rings do not close.
pub(super) fn multi_polygon(store: &impl Store, relation: &Relation) -> MultiPolygon<f64> {
    let mut outers = rings_of(store, relation, Role::Outer);
    let mut inners = combine(rings_of(store, relation, Role::Inner));

    // A member with no role, or an unknown one, is a hole when it falls inside an outer ring
    // and an outer ring otherwise. Deciding by containment is what the role would have said.
    for polygon in combine(rings_of(store, relation, Role::Unnamed)) {
        if outers.iter().any(|outer| outer.contains(&polygon)) {
            inners.push(polygon);
        } else {
            outers.push(polygon);
        }
    }

    let mut polygons = Vec::new();
    for outer in &outers {
        punch(outer, &inners, &mut polygons);
    }
    MultiPolygon::new(polygons)
}

/// The role a member plays in the relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Outer,
    Inner,
    /// Neither of the two, including the empty role most files use for a simple ring.
    Unnamed,
}

impl Role {
    fn matches(self, role: &str) -> bool {
        match self {
            Role::Outer => role == "outer",
            Role::Inner => role == "inner",
            Role::Unnamed => role != "outer" && role != "inner",
        }
    }
}

/// Builds the polygons formed by the way members holding a role.
///
/// A member is either a closed way, and so a ring on its own, or a fragment that closes only
/// once merged with the other fragments of the same role.
fn rings_of(store: &impl Store, relation: &Relation, role: Role) -> Vec<Polygon<f64>> {
    let mut polygons = Vec::new();
    let mut fragments = Vec::new();
    for member in &relation.members {
        if member.kind != MemberKind::Way || !role.matches(&member.role) {
            continue;
        }
        let line = match store.refs(member.reference) {
            Some(refs) => line_string(store, &refs),
            // The way is not in the file, or came after the relation that references it.
            None => LineString::new(Vec::new()),
        };
        if is_ring(&line) {
            polygons.extend(repaired(&Polygon::new(line, Vec::new())));
        } else if line.0.len() >= 2 {
            fragments.push(line);
        }
    }
    for line in merge(&fragments) {
        if is_ring(&line) {
            polygons.extend(repaired(&Polygon::new(line, Vec::new())));
        }
    }
    polygons
}

/// Chains open fragments into the longest lines they form, joining them where they share an
/// endpoint.
///
/// This is what turns the several ways a mapper split a riverbank into the one ring the
/// relation describes. A fragment that finds no neighbour comes back as it went in, and is
/// then dropped by the caller for not closing.
fn merge(fragments: &[LineString<f64>]) -> Vec<LineString<f64>> {
    // Endpoint positions come from the same node coordinates on both sides of a join, so
    // they are compared exactly, as their bit patterns.
    let mut endpoints: HashMap<Key, Vec<usize>> = HashMap::new();
    for (index, fragment) in fragments.iter().enumerate() {
        if let (Some(first), Some(last)) = (fragment.0.first(), fragment.0.last()) {
            endpoints.entry(key(*first)).or_default().push(index);
            endpoints.entry(key(*last)).or_default().push(index);
        }
    }

    let mut used = vec![false; fragments.len()];
    let mut merged = Vec::new();
    for index in 0..fragments.len() {
        if used[index] {
            continue;
        }
        used[index] = true;
        let mut coords = fragments[index].0.clone();
        // Grow at the tail, then at the head, so a fragment taken from the middle of a ring
        // still reaches both of its neighbours.
        extend(&mut coords, fragments, &endpoints, &mut used, End::Tail);
        extend(&mut coords, fragments, &endpoints, &mut used, End::Head);
        merged.push(LineString::new(coords));
    }
    merged
}

/// Which end of the line being grown is looking for a neighbour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Head,
    Tail,
}

/// Repeatedly attaches an unused fragment to one end of the line, until none fits or the
/// line closes.
fn extend(
    coords: &mut Vec<Coord>,
    fragments: &[LineString<f64>],
    endpoints: &HashMap<Key, Vec<usize>>,
    used: &mut [bool],
    end: End,
) {
    loop {
        let Some(tip) = (match end {
            End::Head => coords.first(),
            End::Tail => coords.last(),
        }) else {
            return;
        };
        let tip = *tip;
        if coords.len() > 2 && coords.first() == coords.last() {
            return;
        }
        let Some(next) = endpoints
            .get(&key(tip))
            .into_iter()
            .flatten()
            .copied()
            .find(|index| !used[*index])
        else {
            return;
        };
        used[next] = true;

        // Orient the fragment so that it starts where the line currently ends.
        let mut attached = fragments[next].0.clone();
        let starts_at_tip = attached.first().copied() == Some(tip);
        match end {
            End::Tail => {
                if !starts_at_tip {
                    attached.reverse();
                }
                coords.extend(attached.into_iter().skip(1));
            }
            End::Head => {
                if starts_at_tip {
                    attached.reverse();
                }
                attached.pop();
                attached.extend(coords.iter().copied());
                *coords = attached;
            }
        }
    }
}

/// The bit pattern of a position, so that endpoints can be looked up in a map.
type Key = (u64, u64);

fn key(coord: Coord) -> Key {
    // Negative zero and zero are the same position and must hash alike.
    let normalise = |value: f64| if value == 0.0 { 0.0 } else { value };
    (normalise(coord.x).to_bits(), normalise(coord.y).to_bits())
}

/// Merges polygons that share a role into a set of disjoint ones.
///
/// Members of the same role may touch, overlap or nest, e.g. an island inside a lake inside
/// an outer ring. An even-odd fill gives exactly the semantics that nesting calls for --
/// a ring inside a ring is a hole, and overlapping rings merge -- and yields a valid result.
fn combine(polygons: Vec<Polygon<f64>>) -> Vec<Polygon<f64>> {
    if polygons.len() < 2 {
        return polygons;
    }
    let subject = MultiPolygon::new(polygons);
    subject
        .boolean_op_with_fill_rule(
            &MultiPolygon::new(Vec::new()),
            OpType::Union,
            FillRule::EvenOdd,
        )
        .0
}

/// Adds the outer polygon to the accumulator, punched with the inner polygons it contains.
///
/// An inner polygon may itself have holes, and a hole in a hole is land again: an island in
/// a lake is part of the relation, so those rings are emitted as polygons of their own.
fn punch(outer: &Polygon<f64>, inners: &[Polygon<f64>], accumulator: &mut Vec<Polygon<f64>>) {
    let mut holes: Vec<LineString<f64>> = outer.interiors().to_vec();
    for inner in inners {
        if outer.contains(inner) {
            holes.push(inner.exterior().clone());
            for ring in inner.interiors() {
                let island = repaired(&Polygon::new(ring.clone(), Vec::new()));
                accumulator.extend(island);
            }
        }
    }
    accumulator.extend(repaired(&Polygon::new(outer.exterior().clone(), holes)));
}

/// Returns the polygon as the valid polygons it describes.
///
/// Every polygon is re-noded through the boolean operations, which splits a
/// self-intersecting ring into the several polygons it actually describes and leaves a valid
/// one the same shape, its rings possibly starting elsewhere. It can also come back empty, in
/// which case the ring is dropped rather than allowed to corrupt the result.
///
/// Asking first whether the polygon is valid would spare the valid ones that pass, but the
/// question costs far more than the answer: OGC validation builds a topology graph of the
/// rings, which is superlinear in their length, where the sweep behind the boolean
/// operations is `n log n`. On the relations of a country extract it was nine tenths of the
/// time spent assembling them.
pub(super) fn repaired(polygon: &Polygon<f64>) -> Vec<Polygon<f64>> {
    polygon
        .boolean_op_with_fill_rule(
            &MultiPolygon::new(Vec::new()),
            OpType::Union,
            FillRule::EvenOdd,
        )
        .0
}
