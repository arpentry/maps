//! The change file reader, ported from the Java `XmlChangeSpliteratorTest`.

use std::fs::File;
use std::io::BufReader;

use arpentry_osm::{Change, ChangeKind, Entity, xml};

fn changes(name: &str) -> Vec<Change> {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    let file = BufReader::new(File::open(path).expect("the fixture is checked in"));
    xml::changes(file)
        .map(|change| change.expect("the fixture reads without error"))
        .collect()
}

#[test]
fn reads_the_change_groups_of_a_file() {
    let changes = changes("002.osc.xml");
    assert_eq!(changes.len(), 5);
    let entities: usize = changes.iter().map(|change| change.entities.len()).sum();
    assert_eq!(entities, 36);
    assert!(
        changes
            .iter()
            .all(|change| change.kind == ChangeKind::Create)
    );
}

#[test]
fn reads_the_members_and_tags_of_a_changed_entity() {
    let changes = changes("002.osc.xml");
    let relations: Vec<_> = changes
        .iter()
        .flat_map(|change| &change.entities)
        .filter_map(|entity| match entity {
            Entity::Relation(relation) => Some(relation),
            _ => None,
        })
        .collect();
    assert_eq!(relations.len(), 2);
    assert_eq!(relations[0].tags.get("type"), Some("multipolygon"));
    assert_eq!(relations[0].members.len(), 2);

    let ways: Vec<_> = changes
        .iter()
        .flat_map(|change| &change.entities)
        .filter_map(|entity| match entity {
            Entity::Way(way) => Some(way),
            _ => None,
        })
        .collect();
    let line = ways
        .iter()
        .find(|way| way.id == 40)
        .expect("way 40 is created");
    assert_eq!(line.refs, vec![38, 39]);
    assert_eq!(line.tags.get("type"), Some("line"));
}

/// A change file leaves out the position of a node it deletes, which is an absence rather
/// than a malformed file. It is the reason a node carries an optional position at all.
#[test]
fn a_deleted_node_has_no_position() {
    let changes = changes("004.osc.xml");
    let deletes: Vec<_> = changes
        .iter()
        .filter(|change| change.kind == ChangeKind::Delete)
        .collect();
    assert!(!deletes.is_empty(), "the fixture deletes entities");

    let deleted_nodes: Vec<_> = deletes
        .iter()
        .flat_map(|change| &change.entities)
        .filter_map(|entity| match entity {
            Entity::Node(node) => Some(node),
            _ => None,
        })
        .collect();
    assert!(!deleted_nodes.is_empty(), "the fixture deletes a node");
    for node in deleted_nodes {
        assert!(
            node.coord.is_none(),
            "deleted node {} carries no position",
            node.id
        );
        // The metadata is still there, which is how the change is applied.
        assert!(node.info.is_some());
    }
}

#[test]
fn reads_every_kind_of_change() {
    let kinds: Vec<_> = changes("004.osc.xml")
        .iter()
        .map(|change| change.kind)
        .collect();
    assert!(kinds.contains(&ChangeKind::Delete));
}

/// Rust reads "nan" and "inf" as numbers; a file that places a node there is malformed, and
/// a geometry is spared the coordinate.
#[test]
fn refuses_a_coordinate_that_is_not_a_place() {
    for value in ["nan", "inf", "-infinity", "north"] {
        let file = format!(r#"<osm><node id="1" lon="{value}" lat="0"/></osm>"#);
        let read: arpentry_osm::Result<Vec<_>> = xml::entities(file.as_bytes()).collect();
        assert!(
            matches!(read, Err(arpentry_osm::Error::Malformed { .. })),
            "{value} was read as a longitude"
        );
    }
}
