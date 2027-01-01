//! The geometry builders, ported from the Java `EntityGeometryBuilderTest` and
//! `WayGeometryBuilderTest`, with the parts that have no Java counterpart -- the line merger
//! and the batching store -- covered as well.

use std::borrow::Cow;
use std::cell::Cell;

use arpentry_osm::geometry::{GeometryBuilder, MemoryStore, Store, StoreMut};
use arpentry_osm::{Coord, Entity, Member, MemberKind, Node, Relation, Tags, Way};
use geo::Geometry;

/// The node positions of the Java fixture, by identifier.
const POSITIONS: [(i64, f64, f64); 16] = [
    (0, 0.0, 0.0),
    (1, 0.0, 4.0),
    (2, 4.0, 4.0),
    (3, 4.0, 0.0),
    (4, 1.0, 1.0),
    (5, 1.0, 2.0),
    (6, 2.0, 2.0),
    (7, 2.0, 1.0),
    (8, 4.0, 1.0),
    (9, 4.0, 1.0),
    (10, 5.0, 2.0),
    (11, 5.0, 1.0),
    (12, 2.0, 1.0),
    (13, 2.0, 2.0),
    (14, 3.0, 3.0),
    (15, 3.0, 1.0),
];

fn node(id: i64, x: f64, y: f64) -> Entity {
    Entity::Node(Node {
        id,
        info: None,
        tags: Tags::new(),
        coord: Some(Coord { x, y }),
    })
}

fn way(id: i64, refs: &[i64]) -> Entity {
    Entity::Way(Way {
        id,
        info: None,
        tags: Tags::new(),
        refs: refs.to_vec(),
    })
}

fn tagged_way(id: i64, refs: &[i64], key: &str, value: &str) -> Entity {
    let mut tags = Tags::new();
    tags.insert(key.to_owned(), value.to_owned());
    Entity::Way(Way {
        id,
        info: None,
        tags,
        refs: refs.to_vec(),
    })
}

fn multipolygon(id: i64, members: &[(i64, &str)]) -> Entity {
    let mut tags = Tags::new();
    tags.insert("type".to_owned(), "multipolygon".to_owned());
    Entity::Relation(Relation {
        id,
        info: None,
        tags,
        members: members
            .iter()
            .map(|(reference, role)| Member {
                reference: *reference,
                kind: MemberKind::Way,
                role: (*role).to_owned(),
            })
            .collect(),
    })
}

/// A builder holding the fixture's nodes and ways.
fn builder() -> GeometryBuilder {
    let mut builder = GeometryBuilder::new();
    for (id, x, y) in POSITIONS {
        builder.record(&node(id, x, y));
    }
    for (id, refs) in [
        (0i64, &[][..]),
        (1, &[0, 1, 2, 3]),
        (2, &[0, 1, 2, 3, 0]),
        (3, &[8, 9, 10, 11, 8]),
        (4, &[4, 5, 6, 7, 4]),
        (5, &[12, 13, 14, 15, 12]),
    ] {
        builder.record(&way(id, refs));
    }
    builder
}

#[test]
fn builds_the_point_of_a_node() {
    let mut builder = builder();
    let Some(Geometry::Point(point)) = builder.build(&node(0, 0.0, 0.0)) else {
        panic!("a node has a point")
    };
    assert_eq!((point.x(), point.y()), (0.0, 0.0));
}

#[test]
fn a_node_without_a_position_has_no_geometry() {
    let mut builder = builder();
    let deleted = Entity::Node(Node {
        id: 99,
        info: None,
        tags: Tags::new(),
        coord: None,
    });
    assert!(builder.build(&deleted).is_none());
}

#[test]
fn builds_the_line_of_an_open_way() {
    let mut builder = builder();
    let Some(Geometry::LineString(line)) = builder.build(&way(1, &[0, 1, 2, 3])) else {
        panic!("an open way is a line")
    };
    assert_eq!(line.0.len(), 4);
}

#[test]
fn builds_the_polygon_of_a_closed_way() {
    let mut builder = builder();
    assert!(matches!(
        builder.build(&way(2, &[0, 1, 2, 3, 0])),
        Some(Geometry::Polygon(_))
    ));
}

/// A closed way that a tag marks as a linear feature is a loop, e.g. a roundabout.
#[test]
fn a_closed_way_tagged_as_a_linear_feature_stays_a_line() {
    let mut builder = builder();
    for key in ["highway", "railway", "barrier"] {
        let way = tagged_way(2, &[0, 1, 2, 3, 0], key, "yes");
        assert!(
            matches!(builder.build(&way), Some(Geometry::LineString(_))),
            "a closed way tagged {key} should stay a line"
        );
    }
}

/// A way whose nodes are unknown gets an empty line rather than none: an empty geometry says
/// the geometry could not be built, where `None` says it was never attempted.
#[test]
fn a_way_with_unknown_nodes_gets_an_empty_line() {
    let mut builder = builder();
    let Some(Geometry::LineString(line)) = builder.build(&way(0, &[])) else {
        panic!("a way is always attempted")
    };
    assert!(line.0.is_empty());
}

#[test]
fn skips_unknown_nodes_and_collapses_repeated_positions() {
    let mut builder = builder();
    // Node 99 is unknown, and nodes 8 and 9 share a position.
    let Some(Geometry::LineString(line)) = builder.build(&way(6, &[0, 99, 8, 9, 2])) else {
        panic!("a way is always attempted")
    };
    assert_eq!(line.0.len(), 3);
}

#[test]
fn a_relation_that_is_not_an_area_has_no_geometry() {
    let mut builder = builder();
    let plain = Entity::Relation(Relation {
        id: 0,
        info: None,
        tags: Tags::new(),
        members: Vec::new(),
    });
    assert!(builder.build(&plain).is_none());

    // A coastline is excluded even when it is tagged as a multipolygon: the coastline of a
    // landmass is too large to assemble in memory.
    let Entity::Relation(mut coastline) = multipolygon(1, &[(2, "outer")]) else {
        unreachable!()
    };
    coastline
        .tags
        .insert("natural".to_owned(), "coastline".to_owned());
    assert!(builder.build(&Entity::Relation(coastline)).is_none());
}

#[test]
fn an_area_relation_always_gets_a_geometry_even_when_empty() {
    let mut builder = builder();
    let Some(Geometry::MultiPolygon(multi)) = builder.build(&multipolygon(1, &[])) else {
        panic!("an area relation is always attempted")
    };
    assert!(multi.0.is_empty());
}

#[test]
fn builds_a_multipolygon_with_a_hole() {
    let mut builder = builder();
    // Way 2 is the outer square; ways 4 and 5 are two rings inside it that share an edge.
    let relation = multipolygon(5, &[(2, "outer"), (4, "inner"), (5, "inner")]);
    let Some(Geometry::MultiPolygon(multi)) = builder.build(&relation) else {
        panic!("a multipolygon relation has a multipolygon")
    };
    assert_eq!(
        multi.0.len(),
        1,
        "the two inner rings touch and become one hole"
    );
    assert_eq!(multi.0[0].interiors().len(), 1);
}

/// An inner ring that falls outside the outer ring is not a hole in it.
#[test]
fn an_inner_ring_outside_the_outer_ring_is_not_a_hole() {
    let mut builder = builder();
    let relation = multipolygon(3, &[(2, "outer"), (3, "inner")]);
    let Some(Geometry::MultiPolygon(multi)) = builder.build(&relation) else {
        panic!("a multipolygon relation has a multipolygon")
    };
    assert_eq!(multi.0.len(), 1);
    assert!(multi.0[0].interiors().is_empty());
}

/// A member with no role falls inside an outer ring, so it is a hole: deciding by
/// containment is what the role would otherwise have said.
#[test]
fn a_member_without_a_role_becomes_a_hole_when_it_is_contained() {
    let mut builder = builder();
    let relation = multipolygon(6, &[(2, "outer"), (4, "")]);
    let Some(Geometry::MultiPolygon(multi)) = builder.build(&relation) else {
        panic!("a multipolygon relation has a multipolygon")
    };
    assert_eq!(multi.0.len(), 1);
    assert_eq!(multi.0[0].interiors().len(), 1);
}

/// A ring split across several open ways closes only once they are merged, which is how
/// mappers usually draw a long boundary.
#[test]
fn merges_open_ways_into_a_ring() {
    let mut builder = GeometryBuilder::new();
    for (id, x, y) in [
        (1i64, 0.0, 0.0),
        (2, 0.0, 4.0),
        (3, 4.0, 4.0),
        (4, 4.0, 0.0),
    ] {
        builder.record(&node(id, x, y));
    }
    // Four fragments of one square, given out of order and two of them reversed.
    builder.record(&way(10, &[1, 2]));
    builder.record(&way(11, &[4, 3]));
    builder.record(&way(12, &[2, 3]));
    builder.record(&way(13, &[4, 1]));
    let relation = multipolygon(
        7,
        &[(10, "outer"), (11, "outer"), (12, "outer"), (13, "outer")],
    );

    let Some(Geometry::MultiPolygon(multi)) = builder.build(&relation) else {
        panic!("a multipolygon relation has a multipolygon")
    };
    assert_eq!(multi.0.len(), 1, "the four fragments form one ring");
    assert!(
        (geo::Area::unsigned_area(&multi) - 16.0).abs() < 1e-9,
        "the ring is the 4 by 4 square, area {}",
        geo::Area::unsigned_area(&multi)
    );
}

/// A store that answers in batches, as a database-backed one would, and counts its round
/// trips. Building the line of a way must cost exactly one.
#[derive(Debug, Default)]
struct CountingStore {
    inner: MemoryStore,
    batches: Cell<usize>,
}

impl Store for CountingStore {
    fn coord(&self, node: i64) -> Option<Coord> {
        self.inner.coord(node)
    }

    fn coords(&self, nodes: &[i64]) -> Vec<Option<Coord>> {
        self.batches.set(self.batches.get() + 1);
        nodes.iter().map(|node| self.inner.coord(*node)).collect()
    }

    fn refs(&self, way: i64) -> Option<Cow<'_, [i64]>> {
        self.inner.refs(way)
    }
}

impl StoreMut for CountingStore {
    fn put_coord(&mut self, node: i64, coord: Coord) {
        self.inner.put_coord(node, coord);
    }

    fn put_refs(&mut self, way: i64, refs: &[i64]) {
        self.inner.put_refs(way, refs);
    }
}

#[test]
fn a_way_reads_a_batching_store_in_one_batch() {
    let mut builder = GeometryBuilder::with_store(CountingStore::default());
    for (id, x, y) in POSITIONS {
        builder.record(&node(id, x, y));
    }
    let before = builder.store().batches.get();
    builder.build(&way(1, &[0, 1, 99, 2, 3]));
    assert_eq!(builder.store().batches.get() - before, 1);
}
