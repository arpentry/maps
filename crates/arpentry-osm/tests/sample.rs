//! Reads the sample dataset in both formats, ported from the Java `OsmSampleTest`.
//!
//! The two files hold the same data, so the same counts are asserted against both: a
//! difference between them is a bug in one of the readers rather than in the fixture.

use std::fs::File;
use std::io::BufReader;

use arpentry_osm::{Entity, Error, pbf, xml};

/// What one pass over a file saw.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    headers: usize,
    bounds: usize,
    nodes: usize,
    ways: usize,
    relations: usize,
}

fn count(entities: impl Iterator<Item = arpentry_osm::Result<Entity>>) -> Counts {
    let mut counts = Counts::default();
    for entity in entities {
        match entity.expect("the sample file reads without error") {
            Entity::Header(header) => {
                assert_eq!(header.writing_program.as_deref(), Some("osmium/1.16.0"));
                counts.headers += 1;
            }
            Entity::Bound(bound) => {
                assert!(
                    (bound.min_lat - 0.0).abs() < 1e-6,
                    "min_lat: {}",
                    bound.min_lat
                );
                assert!(
                    (bound.min_lon - 0.0).abs() < 1e-6,
                    "min_lon: {}",
                    bound.min_lon
                );
                assert!(
                    (bound.max_lat - 20.0).abs() < 1e-6,
                    "max_lat: {}",
                    bound.max_lat
                );
                assert!(
                    (bound.max_lon - 20.0).abs() < 1e-6,
                    "max_lon: {}",
                    bound.max_lon
                );
                counts.bounds += 1;
            }
            Entity::Node(_) => counts.nodes += 1,
            Entity::Way(_) => counts.ways += 1,
            Entity::Relation(_) => counts.relations += 1,
        }
    }
    counts
}

const EXPECTED: Counts = Counts {
    headers: 1,
    bounds: 1,
    nodes: 27,
    ways: 7,
    relations: 2,
};

fn open(name: &str) -> BufReader<File> {
    BufReader::new(File::open(path(name)).expect("the fixture is checked in"))
}

fn path(name: &str) -> String {
    format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn reader() -> pbf::Reader {
    pbf::Reader::open(path("sample.osm.pbf")).expect("the fixture is a pbf file")
}

#[test]
fn reads_the_sample_pbf() {
    assert_eq!(count(reader().entities()), EXPECTED);
}

#[test]
fn reads_the_sample_xml() {
    assert_eq!(count(xml::entities(open("sample.osm.xml"))), EXPECTED);
}

/// The formats encode the same dataset differently -- dense nodes and a string table against
/// attributes -- so the entities they decode to are compared directly.
#[test]
fn the_two_formats_agree() {
    let mut from_pbf: Vec<_> = reader()
        .entities()
        .map(|entity| entity.expect("the sample file reads without error"))
        .collect();
    let mut from_xml: Vec<_> = xml::entities(open("sample.osm.xml"))
        .map(|entity| entity.expect("the sample file reads without error"))
        .collect();
    from_pbf.sort_by_key(sort_key);
    from_xml.sort_by_key(sort_key);

    for (pbf, xml) in from_pbf.iter().zip(&from_xml) {
        match (pbf, xml) {
            // The header of a PBF file carries the bbox in the same block, whereas the XML
            // header carries the generator only; only the entities are compared here.
            (Entity::Header(_) | Entity::Bound(_), _) => {}
            // Positions are compared at the resolution the formats share. PBF stores a
            // coordinate as an integer count of nanodegrees, so 3.4 decodes to
            // 3.4000000000000004, where the XML reader parses the literal 3.4. Neither is
            // wrong and no reader can reconcile them: a nanodegree is the finer of the two.
            (Entity::Node(left), Entity::Node(right)) => {
                let (a, b) = (
                    left.coord.expect("a node has a position"),
                    right.coord.unwrap(),
                );
                assert!(
                    (a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9,
                    "node {}",
                    left.id
                );
                assert_eq!(
                    (left.id, &left.info, &left.tags),
                    (right.id, &right.info, &right.tags),
                );
            }
            _ => assert_eq!(pbf, xml, "the two formats disagree"),
        }
    }
    assert_eq!(from_pbf.len(), from_xml.len());
}

fn sort_key(entity: &Entity) -> (u8, i64) {
    let kind = match entity {
        Entity::Header(_) => 0,
        Entity::Bound(_) => 1,
        Entity::Node(_) => 2,
        Entity::Way(_) => 3,
        Entity::Relation(_) => 4,
    };
    (kind, entity.id().unwrap_or(0))
}

/// The indexed reader seeks over payloads where the stream pulls every byte through one
/// thread. Two paths through one format, so they have to arrive at the same entities.
#[test]
fn the_reader_and_the_stream_agree() {
    let reader = reader();
    assert!(
        reader.len() >= 2,
        "a header block and at least one data block"
    );

    let indexed: Vec<Entity> = reader
        .entities()
        .map(|entity| entity.expect("the sample file reads without error"))
        .collect();

    let streamed: Vec<Entity> = pbf::Entities::new(pbf::stream(open("sample.osm.pbf")))
        .map(|entity| entity.expect("the sample file reads without error"))
        .collect();

    assert_eq!(indexed, streamed);
}

/// The reader is stated over a capability rather than over a file, so a fixture already in
/// memory reads the same way -- which is what keeps the fast path testable without a disk.
#[test]
fn reads_a_source_held_in_memory() {
    let bytes = std::fs::read(path("sample.osm.pbf")).expect("the fixture is checked in");
    let reader = pbf::Reader::new(bytes).expect("the fixture is a pbf file");
    assert_eq!(count(reader.entities()), EXPECTED);
}

/// Blocks are asked for by number, so a pool can take them in any order.
#[test]
fn reads_blocks_out_of_order() {
    let reader = reader();
    let forwards: Vec<_> = (0..reader.len())
        .map(|index| reader.block(index).expect("the block decodes"))
        .collect();
    let backwards: Vec<_> = (0..reader.len())
        .rev()
        .map(|index| reader.block(index).expect("the block decodes"))
        .collect();
    assert_eq!(forwards, backwards.into_iter().rev().collect::<Vec<_>>());
}

/// The header describes the file, and is reachable without walking it.
#[test]
fn reads_the_header_on_its_own() {
    let header = reader().header().expect("the fixture has a header block");
    assert_eq!(
        header.header.writing_program.as_deref(),
        Some("osmium/1.16.0")
    );
    assert!(header.bound.is_some());
}

/// Walking the views copies nothing, so this checks they see what the owned path sees.
#[test]
fn the_views_agree_with_the_owned_entities() {
    let mut nodes = 0;
    let mut ways = 0;
    let mut tagged = 0;
    let reader = reader();
    for block in reader.blocks() {
        let block = block.expect("the sample file reads without error");
        let Some(data) = block.data() else { continue };

        for node in data.nodes() {
            let owned = node.to_node();
            assert_eq!(node.id(), owned.id);
            assert_eq!(Some(node.coord()), owned.coord);
            assert_eq!(node.tags().len(), owned.tags.len());
            for (key, value) in node.tags() {
                assert_eq!(owned.tags.get(key), Some(value));
                tagged += 1;
            }
            nodes += 1;
        }
        for way in data.ways() {
            let owned = way.to_way();
            assert_eq!(way.refs().collect::<Vec<_>>(), owned.refs);
            assert_eq!(way.id(), owned.id);
            ways += 1;
        }
        for relation in data.relations() {
            let owned = relation.to_relation();
            let members: Vec<_> = relation.members().map(|m| (m.reference, m.kind)).collect();
            let owned_members: Vec<_> = owned
                .members
                .iter()
                .map(|m| (m.reference, m.kind))
                .collect();
            assert_eq!(members, owned_members);
        }
    }
    assert_eq!((nodes, ways), (27, 7));
    assert!(tagged > 0, "the sample carries tags");
}

/// A blob header announcing a payload of a length, framed as a file frames it.
fn framed(datasize: u32) -> Vec<u8> {
    let mut header = vec![0x0a, 7];
    header.extend(b"OSMData");
    // Field 3, `datasize`, as a varint.
    header.push(0x18);
    let mut rest = datasize;
    while rest >= 0x80 {
        header.push((rest & 0x7f) as u8 | 0x80);
        rest >>= 7;
    }
    header.push((rest & 0x7f) as u8);
    let mut bytes = u32::try_from(header.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend(header);
    bytes
}

/// The lengths of a file are what it claims, and the format bounds them: a header is under
/// 64 KiB and a blob under 32 MiB. Past that a file is refused before anything is allocated,
/// whichever way it is read.
#[test]
fn refuses_lengths_the_format_does_not_allow() {
    let header_of_gigabytes = u32::MAX.to_be_bytes().to_vec();
    let blob_of_gigabytes = framed(i32::MAX as u32);
    // A blob whose block inflates to 2^63 bytes: `raw_size`, then an empty `zlib_data`.
    let mut wrapper = vec![0x10];
    wrapper.extend([0x80; 9]);
    wrapper.extend([0x01, 0x1a, 0x00]);
    let mut block_of_exabytes = framed(u32::try_from(wrapper.len()).unwrap());
    block_of_exabytes.extend(wrapper);

    for bytes in [header_of_gigabytes, blob_of_gigabytes, block_of_exabytes] {
        let indexed = pbf::Reader::new(bytes.as_slice())
            .and_then(|reader| reader.block(0))
            .unwrap_err();
        assert!(matches!(indexed, Error::Malformed { .. }), "{indexed}");
        let streamed = pbf::stream(bytes.as_slice()).next().unwrap().unwrap_err();
        assert!(matches!(streamed, Error::Malformed { .. }), "{streamed}");
    }
}

/// A download that stops inside the length of the next blob is truncated, not finished.
#[test]
fn reports_a_file_that_ends_inside_a_length() {
    let whole = std::fs::read(path("sample.osm.pbf")).unwrap();
    for extra in 1..4 {
        let mut bytes = whole.clone();
        bytes.extend(&[0; 3][..extra]);
        assert!(pbf::Reader::new(bytes.as_slice()).is_err());
        let last = pbf::stream(bytes.as_slice()).last().unwrap();
        assert!(last.is_err(), "{extra} bytes past the last blob");
    }
}
