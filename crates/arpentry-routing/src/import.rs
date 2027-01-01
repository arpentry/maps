//! An OpenStreetMap PBF file into a [`Graph`].
//!
//! Two passes over the file, each over its blocks in parallel. The first keeps the ways some
//! profile may travel and counts how many times each node is named: a node named twice, or
//! at the end of a way, is a junction. The second reads the positions of the nodes the ways
//! name. A way is then cut at its junctions into edges.
//!
//! As `GraphHopper` does, a node the extract does not hold cuts the way (its neighbours
//! become the ends of what remains), and a way that comes back to where it started is split
//! at its middle so that no edge is a loop.
//!
//! Given a [`Terrain`], every edge is then laid on the ground ([`crate::ground`]).

use std::path::Path;

use arpentry_dem::terrain::Terrain;
use arpentry_osm::pbf::Reader;
use rayon::prelude::*;

use crate::Result;
use crate::graph::{Graph, Way};
use crate::ground::elevate;
use crate::point::Point;
use crate::profile::{Class, Profile, Speeds};

/// The ways some profile may travel: their nodes end to end, where each way ends, the
/// speeds it allows and its class.
#[derive(Default)]
struct Ways {
    nodes: Vec<i64>,
    ends: Vec<usize>,
    speeds: Vec<[Speeds; 3]>,
    classes: Vec<Class>,
    /// Whether the way is a bridge or a tunnel: off the ground the model describes.
    structures: Vec<bool>,
}

/// The nodes the ways name, by index in `ids`: where each is, and whether it is a junction.
struct Nodes {
    ids: Vec<i64>,
    points: Vec<Point>,
    present: Vec<bool>,
    junction: Vec<bool>,
}

/// Reads the routable graph out of a PBF file, laid on a terrain if one is given.
///
/// # Panics
///
/// If the ways name 2^32 nodes or more, or the graph would hold 2^32 vertices or more.
pub fn import(path: &Path, terrain: Option<&Terrain>) -> Result<Graph> {
    let reader = Reader::open(path)?;
    let ways = read_ways(&reader)?;

    // Every node a way names, once, and whether it is named more than once.
    let mut sorted = ways.nodes.clone();
    sorted.par_sort_unstable();
    let mut ids: Vec<i64> = Vec::new();
    let mut junction: Vec<bool> = Vec::new();
    for run in sorted.chunk_by(|a, b| a == b) {
        ids.push(run[0]);
        junction.push(run.len() > 1);
    }
    drop(sorted);
    let indices: Vec<u32> = ways
        .nodes
        .par_iter()
        .map(|id| {
            let index = ids.binary_search(id).expect("a node every way names");
            u32::try_from(index).expect("fewer than 2^32 nodes")
        })
        .collect();
    let (points, present) = locate(&reader, &ids)?;
    let mut nodes = Nodes {
        ids,
        points,
        present,
        junction,
    };
    mark_junctions(&ways, &indices, &mut nodes);
    let (points, mut edges, structures) = cut(&ways, &indices, &nodes);
    // The edges hold all that is kept of these; over the planet they are a hundred GB.
    drop((ways, indices, nodes));
    if let Some(terrain) = terrain {
        elevate(&mut edges, &structures, terrain)?;
    }
    Ok(Graph::new(points, edges))
}

/// The first pass: the ways some profile may travel.
fn read_ways(reader: &Reader) -> Result<Ways> {
    let blocks: Vec<Ways> = reader
        .par_blocks()
        .map(|block| -> Result<Ways> {
            let block = block?;
            let mut ways = Ways::default();
            for way in block.data().into_iter().flat_map(|data| data.ways()) {
                if way.len() < 2 {
                    continue;
                }
                let tags = way.tags();
                let speeds = Profile::ALL.map(|profile| profile.speeds(&|key| tags.get(key)));
                if !speeds.iter().any(|speeds| speeds.is_open()) {
                    continue;
                }
                // A profile takes only a `highway` that has a class, which a test of the
                // profiles holds to.
                let Some(class) = tags.get("highway").and_then(Class::of) else {
                    continue;
                };
                ways.nodes.extend(way.refs());
                ways.ends.push(ways.nodes.len());
                ways.speeds.push(speeds);
                ways.classes.push(class);
                let lifted = |key| tags.get(key).is_some_and(|value| value != "no");
                ways.structures.push(lifted("bridge") || lifted("tunnel"));
            }
            Ok(ways)
        })
        .collect::<Result<_>>()?;
    let mut ways = Ways::default();
    for block in blocks {
        let offset = ways.nodes.len();
        ways.nodes.extend(block.nodes);
        ways.ends
            .extend(block.ends.into_iter().map(|end| end + offset));
        ways.speeds.extend(block.speeds);
        ways.classes.extend(block.classes);
        ways.structures.extend(block.structures);
    }
    Ok(ways)
}

/// The second pass: where the nodes with these identifiers are, and which the file holds.
fn locate(reader: &Reader, ids: &[i64]) -> Result<(Vec<Point>, Vec<bool>)> {
    let found: Vec<Vec<(usize, Point)>> = reader
        .par_blocks()
        .map(|block| -> Result<Vec<(usize, Point)>> {
            let block = block?;
            let mut found = Vec::new();
            for node in block.data().into_iter().flat_map(|data| data.nodes()) {
                if let Ok(index) = ids.binary_search(&node.id()) {
                    let coord = node.coord();
                    found.push((index, Point::from_degrees(coord.x, coord.y)));
                }
            }
            Ok(found)
        })
        .collect::<Result<_>>()?;
    let mut points = vec![Point::default(); ids.len()];
    let mut present = vec![false; ids.len()];
    for (index, point) in found.into_iter().flatten() {
        points[index] = point;
        present[index] = true;
    }
    Ok((points, present))
}

/// The ends of ways and the nodes either side of a missing one are junctions too; and a way
/// that loops back on itself gets one more, half way round.
fn mark_junctions(ways: &Ways, indices: &[u32], nodes: &mut Nodes) {
    let mut start = 0;
    for &end in &ways.ends {
        let way = &indices[start..end];
        start = end;
        nodes.junction[way[0] as usize] = true;
        nodes.junction[way[way.len() - 1] as usize] = true;
        for (i, &node) in way.iter().enumerate() {
            if !nodes.present[node as usize] {
                if i > 0 {
                    nodes.junction[way[i - 1] as usize] = true;
                }
                if let Some(&next) = way.get(i + 1) {
                    nodes.junction[next as usize] = true;
                }
            }
        }
        let mut from = 0;
        for i in 1..way.len() {
            if nodes.junction[way[i] as usize] {
                if way[i] == way[from] && i - from > 1 {
                    nodes.junction[way[from + (i - from) / 2] as usize] = true;
                }
                from = i;
            }
        }
    }
}

/// Numbers the junctions in the order of their identifiers and cuts the ways into edges
/// between them: the junctions' positions, the edges, and whether each is a structure.
fn cut(ways: &Ways, indices: &[u32], nodes: &Nodes) -> (Vec<Point>, Vec<Way>, Vec<bool>) {
    let mut vertex = vec![u32::MAX; nodes.ids.len()];
    let mut points = Vec::new();
    for (index, &junction) in nodes.junction.iter().enumerate() {
        if junction && nodes.present[index] {
            vertex[index] = u32::try_from(points.len()).expect("fewer than 2^32 vertices");
            points.push(nodes.points[index]);
        }
    }

    let mut edges = Vec::new();
    let mut structures = Vec::new();
    let mut start = 0;
    let attributes = ways.speeds.iter().zip(&ways.classes).zip(&ways.structures);
    for (&end, ((&speeds, &class), &structure)) in ways.ends.iter().zip(attributes) {
        let way = &indices[start..end];
        start = end;
        let mut tail: Option<u32> = None;
        let mut shape: Vec<Point> = Vec::new();
        let mut previous = u32::MAX;
        for &node in way {
            if node == previous {
                continue;
            }
            previous = node;
            if !nodes.present[node as usize] {
                tail = None;
                shape.clear();
                continue;
            }
            shape.push(nodes.points[node as usize]);
            let head = vertex[node as usize];
            if head != u32::MAX {
                if let Some(tail) = tail.filter(|&tail| tail != head) {
                    edges.push(Way {
                        tail,
                        head,
                        shape: shape.clone(),
                        heights: Vec::new(),
                        stretches: Vec::new(),
                        speeds,
                        class,
                    });
                    structures.push(structure);
                }
                tail = Some(head);
                shape.clear();
                shape.push(nodes.points[node as usize]);
            }
        }
    }
    (points, edges, structures)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A protobuf field of bytes.
    fn field(number: u8, bytes: &[u8]) -> Vec<u8> {
        let mut message = vec![number << 3 | 2];
        message.extend(varint(bytes.len() as u64));
        message.extend(bytes);
        message
    }

    fn varint(mut value: u64) -> Vec<u8> {
        let mut bytes = Vec::new();
        while value >= 0x80 {
            bytes.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        bytes.push((value & 0x7f) as u8);
        bytes
    }

    fn zigzag(value: i64) -> Vec<u8> {
        varint((value << 1 ^ value >> 63).cast_unsigned())
    }

    fn blob(kind: &str, message: &[u8]) -> Vec<u8> {
        let blob = field(1, message);
        let mut header = field(1, kind.as_bytes());
        header.push(3 << 3);
        header.extend(varint(blob.len() as u64));
        let mut framed = u32::try_from(header.len()).unwrap().to_be_bytes().to_vec();
        framed.extend(header);
        framed.extend(blob);
        framed
    }

    /// The graph of an extract of residential streets: its nodes, each a thousandth of a
    /// degree east of the one numbered before it, and the nodes of each street.
    fn streets(nodes: &[i64], ways: &[&[i64]]) -> Graph {
        let mut group = Vec::new();
        for &id in nodes {
            // In units of a hundred nanodegrees.
            let mut node = vec![1 << 3];
            node.extend(zigzag(id));
            node.push(8 << 3);
            node.extend(zigzag(46 * 10_000_000));
            node.push(9 << 3);
            node.extend(zigzag(id * 10_000));
            group.extend(field(1, &node));
        }
        for way in ways {
            let mut refs = Vec::new();
            let mut previous = 0;
            for &id in *way {
                refs.extend(zigzag(id - previous));
                previous = id;
            }
            let tags = [field(2, &[1]), field(3, &[2])].concat();
            group.extend(field(3, &[vec![1 << 3, 1], tags, field(8, &refs)].concat()));
        }
        let strings: Vec<u8> = ["", "highway", "residential"]
            .iter()
            .flat_map(|string| field(1, string.as_bytes()))
            .collect();
        let block = [field(1, &strings), field(2, &group)].concat();
        let file = tempfile::NamedTempFile::new().unwrap();
        let bytes = [blob("OSMHeader", &[]), blob("OSMData", &block)].concat();
        std::fs::write(file.path(), bytes).unwrap();
        import(file.path(), None).unwrap()
    }

    /// Each edge as the nodes it runs through.
    fn edges(graph: &Graph) -> Vec<Vec<i64>> {
        #[expect(clippy::cast_possible_truncation, reason = "a node's number")]
        let node = |point: &Point| (point.lon() * 1000.0).round() as i64;
        (0..graph.edges().len())
            .map(|edge| {
                let edge = u32::try_from(edge).unwrap();
                graph.shape(edge).iter().map(node).collect()
            })
            .collect()
    }

    #[test]
    fn streets_are_cut_where_they_meet_and_nowhere_else() {
        // They cross at 3, in the middle of both.
        let graph = streets(&[1, 2, 3, 4, 5, 6], &[&[1, 2, 3, 4], &[5, 3, 6]]);
        let cut = [vec![1, 2, 3], vec![3, 4], vec![5, 3], vec![3, 6]];
        assert_eq!(edges(&graph), cut);
        assert_eq!(graph.vertices(), 5);
    }

    #[test]
    fn a_node_the_extract_does_not_hold_cuts_its_street() {
        let graph = streets(&[1, 2, 4, 5], &[&[1, 2, 3, 4, 5]]);
        assert_eq!(edges(&graph), [[1, 2], [4, 5]]);
    }

    #[test]
    fn a_street_that_comes_back_to_its_start_is_split_so_that_no_edge_is_a_loop() {
        let graph = streets(&[1, 2, 3, 4], &[&[1, 2, 3, 4, 1]]);
        assert_eq!(edges(&graph), [[1, 2, 3], [3, 4, 1]]);
        // A lollipop: the loop is in the middle of the street, not at its start.
        let graph = streets(&[1, 2, 3, 4, 5], &[&[1, 2, 3, 4, 5, 2]]);
        let tails = graph.edges().iter().all(|edge| edge.tail != edge.head);
        assert!(tails && graph.edges().len() == 3, "{:?}", edges(&graph));
    }
}
