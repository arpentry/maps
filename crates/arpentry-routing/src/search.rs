//! The query on a customizable contraction hierarchy: an elimination-tree search, and the
//! unpacking of what it found into the edges of the graph.
//!
//! Both are stated over [`Records`], whatever holds the vertices' upward arcs -- the whole
//! hierarchy in memory, or the blocks of an archive read so far -- so the in-memory check
//! and the archive answer through one code path.
//!
//! **The search** needs no priority queue. In a hierarchy contracted in nested-dissection
//! order, every upward neighbour of a vertex is one of its ancestors in the elimination tree,
//! so relaxing the ancestors of the start in increasing rank settles each before it is
//! scanned. The set it visits depends on the start alone, which is what makes it possible
//! to fetch that set before searching.

use std::collections::{HashMap, HashSet};

use crate::graph::{CLOSED, Direction};

/// What an arc of the hierarchy stands for in one direction, packed into four bytes: an
/// edge of the graph, two arcs through a middle vertex, or nothing where no path takes the
/// arc that way.
///
/// Packed because there are two per arc: in the build, tens of millions of them, and in a
/// reader, every arc of every block it holds. The packing is this type's alone: the high
/// bit marks an edge, and every bit set marks nothing. Any four bytes are a `Via`, so a
/// reader views a block's column of them where it lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(transparent)]
pub(crate) struct Via(u32);

/// What an arc expands into, one step down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expansion {
    /// An edge, by its index where the record that names it lives.
    Edge(u32),
    /// The arc from its lower end to this vertex, then the arc from this vertex to its
    /// higher end: both lower in the tree than the arc they make.
    Through(u32),
}

#[cfg_attr(
    not(feature = "build"),
    expect(
        dead_code,
        reason = "a Via is made by customization and the writer; a reader only decodes one"
    )
)]
impl Via {
    const EDGE: u32 = 1 << 31;

    /// An arc no path takes in this direction.
    pub(crate) const NONE: Via = Via(u32::MAX);

    /// An arc that is an edge.
    ///
    /// # Panics
    ///
    /// If `index` is 2^31 or more.
    pub(crate) fn edge(index: u32) -> Self {
        assert!(index < Self::EDGE, "fewer than 2^31 edges");
        Via(Self::EDGE | index)
    }

    /// An arc that is a path through a middle vertex.
    ///
    /// # Panics
    ///
    /// If `vertex` is 2^31 or more.
    pub(crate) fn through(vertex: u32) -> Self {
        assert!(vertex < Self::EDGE, "fewer than 2^31 vertices");
        Via(vertex)
    }

    /// What the arc expands into, or `None` where no path takes it this way.
    pub(crate) fn expansion(self) -> Option<Expansion> {
        match self {
            Via::NONE => None,
            Via(bits) if bits & Self::EDGE != 0 => Some(Expansion::Edge(bits & !Self::EDGE)),
            Via(vertex) => Some(Expansion::Through(vertex)),
        }
    }

    /// The four bytes an archive stores.
    pub(crate) fn to_bits(self) -> u32 {
        self.0
    }
}

/// The parent of a root of the elimination tree.
pub(crate) const NO_PARENT: u32 = u32::MAX;

/// What a vertex knows of the hierarchy above it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Record<'a> {
    /// Its parent in the elimination tree: the lowest of its upward neighbours.
    pub parent: u32,
    /// Its upward neighbours, ascending.
    pub heads: &'a [u32],
    /// The weight of each arc from this vertex up to the neighbour.
    pub up: &'a [u32],
    /// The weight of each arc from the neighbour down to this vertex.
    pub down: &'a [u32],
    /// What each arc stands for, in each direction.
    pub via_up: &'a [Via],
    pub via_down: &'a [Via],
    /// Where the record lives, so that an edge it names can be found again.
    pub source: u32,
}

/// Whatever holds the hierarchy's records, or the part of them read so far.
pub(crate) trait Records {
    fn record(&self, vertex: u32) -> Option<Record<'_>>;
}

/// A start or end of a search: a vertex, and what it costs to reach it from the point the
/// route really starts at (or to reach that point from it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seed {
    pub vertex: u32,
    pub weight: u32,
}

/// The best path the search found: its weight, and the vertices it climbs and descends.
/// Consecutive vertices are joined by one arc of the hierarchy.
///
/// The weight is a sum of arcs, and wider than an arc's: a walk across a continent is more
/// milliseconds than an arc's 32 bits count, 1,193 hours, and a sum held to them would
/// stop at [`CLOSED`] and read as no path at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub weight: u64,
    pub vertices: Vec<u32>,
}

/// The vertex a record was missing for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Missing(pub u32);

/// Every vertex a search from these seeds visits: the seeds and their ancestors, ascending.
pub(crate) fn ancestors(records: &impl Records, seeds: &[Seed]) -> Result<Vec<u32>, Missing> {
    let mut seen = HashSet::new();
    for seed in seeds {
        let mut vertex = seed.vertex;
        while vertex != NO_PARENT && seen.insert(vertex) {
            vertex = records.record(vertex).ok_or(Missing(vertex))?.parent;
        }
    }
    let mut ancestors: Vec<u32> = seen.into_iter().collect();
    ancestors.sort_unstable();
    Ok(ancestors)
}

/// The weight from the seeds to each vertex an open path reaches above them, with the vertex
/// each was reached from. A vertex no open path reaches is not in it.
type Reached = HashMap<u32, (u64, u32)>;

/// A search from the seeds up the tree, following the arcs in `direction`: up the
/// hierarchy from where a route starts, or down it, reversed, from where it ends.
fn climb(records: &impl Records, seeds: &[Seed], direction: Direction) -> Result<Reached, Missing> {
    let mut reached: Reached = HashMap::new();
    let reach = |vertex: u32, weight: u64, from: u32, reached: &mut Reached| {
        let entry = reached.entry(vertex).or_insert((weight, from));
        if weight < entry.0 {
            *entry = (weight, from);
        }
    };
    for seed in seeds.iter().filter(|seed| seed.weight != CLOSED) {
        reach(seed.vertex, u64::from(seed.weight), NO_PARENT, &mut reached);
    }
    for vertex in ancestors(records, seeds)? {
        let Some(&(weight, _)) = reached.get(&vertex) else {
            continue;
        };
        let record = records.record(vertex).ok_or(Missing(vertex))?;
        let arcs = match direction {
            Direction::Forward => record.up,
            Direction::Backward => record.down,
        };
        for (&head, &arc) in record.heads.iter().zip(arcs) {
            if arc != CLOSED {
                reach(head, weight + u64::from(arc), vertex, &mut reached);
            }
        }
    }
    Ok(reached)
}

/// The weight from `vertex` up to every vertex above it that an open path reaches, or from
/// each down to it for `Backward`, ascending by vertex: one end of every path a search
/// from `vertex` could find, which a path's other end meets at a common ancestor.
///
/// These are a matrix's, which keeps a time in 32 bits: a vertex further than they count
/// is left out, as one no path reaches.
pub(crate) fn reach(
    records: &impl Records,
    vertex: u32,
    direction: Direction,
) -> Result<Vec<(u32, u32)>, Missing> {
    let reached = climb(records, &[Seed { vertex, weight: 0 }], direction)?;
    let mut reach: Vec<(u32, u32)> = reached
        .into_iter()
        .filter_map(|(vertex, (weight, _))| {
            let weight = u32::try_from(weight)
                .ok()
                .filter(|&weight| weight < CLOSED)?;
            Some((vertex, weight))
        })
        .collect();
    reach.sort_unstable();
    Ok(reach)
}

/// The best path from any source to any target, or `None` if none is open.
pub(crate) fn search(
    records: &impl Records,
    sources: &[Seed],
    targets: &[Seed],
) -> Result<Option<Found>, Missing> {
    let forward = climb(records, sources, Direction::Forward)?;
    let backward = climb(records, targets, Direction::Backward)?;
    let mut best: Option<(u64, u32)> = None;
    for (&vertex, &(there, _)) in &forward {
        if let Some(&(back, _)) = backward.get(&vertex) {
            let weight = there + back;
            if best.is_none_or(|(best, at)| (weight, vertex) < (best, at)) {
                best = Some((weight, vertex));
            }
        }
    }
    let Some((weight, meeting)) = best else {
        return Ok(None);
    };
    let mut vertices = Vec::new();
    let mut vertex = meeting;
    while vertex != NO_PARENT {
        vertices.push(vertex);
        vertex = forward[&vertex].1;
    }
    vertices.reverse();
    let mut vertex = backward[&meeting].1;
    while vertex != NO_PARENT {
        vertices.push(vertex);
        vertex = backward[&vertex].1;
    }
    Ok(Some(Found { weight, vertices }))
}

/// An edge of the graph on the unpacked path: where its record lives, its index there, and
/// whether the path takes it from its lower to its higher end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Step {
    pub source: u32,
    pub edge: u32,
    pub upward: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item<E> {
    Arc { from: u32, to: u32 },
    Edge(E),
}

/// A path being unpacked from arcs of the hierarchy into edges of the graph, each edge
/// made into an `E` as soon as it is found.
///
/// An arc unpacks through the record of its lower end, and a middle vertex is lower than
/// both ends, so unpacking walks down the tree. Where the records at hand run out it stops
/// and says which are missing; it resumes with whatever records come next, which need not
/// include the ones it had before. An edge is made into an `E` while the record that names
/// it is at hand, so that nothing the path keeps refers to a record: a reader can drop the
/// records it unpacked once it is done with them.
#[derive(Debug)]
pub(crate) struct Unpacking<E> {
    items: Vec<Item<E>>,
}

impl<E> Unpacking<E> {
    pub(crate) fn new(vertices: &[u32]) -> Self {
        Unpacking {
            items: vertices
                .windows(2)
                .map(|pair| Item::Arc {
                    from: pair[0],
                    to: pair[1],
                })
                .collect(),
        }
    }

    /// Unpacks as far as the records allow, making each edge found into an `E` with `edge`
    /// while its record is at hand, and returns the vertices whose records it lacked,
    /// ascending. Empty once the path is all edges.
    pub(crate) fn expand<R: Records>(
        &mut self,
        records: &R,
        mut edge: impl FnMut(&R, Step) -> E,
    ) -> Vec<u32> {
        let mut missing = Vec::new();
        let mut done = Vec::with_capacity(self.items.len());
        let mut pending: Vec<Item<E>> = self.items.drain(..).rev().collect();
        while let Some(item) = pending.pop() {
            let Item::Arc { from, to } = item else {
                done.push(item);
                continue;
            };
            let (lower, upper) = (from.min(to), from.max(to));
            let Some(record) = records.record(lower) else {
                missing.push(lower);
                done.push(item);
                continue;
            };
            let upward = from == lower;
            let vias = if upward {
                record.via_up
            } else {
                record.via_down
            };
            // A record without the arc, with the arc closed, or through a vertex no lower,
            // which would unpack without end, is not the one the path was found through:
            // only an archive at fault has one, and it counts as a record missing.
            let arc = record.heads.binary_search(&upper).ok();
            let expansion = arc.and_then(|arc| vias[arc].expansion());
            let Some(expansion) = expansion.filter(|&expansion| match expansion {
                Expansion::Through(middle) => middle < lower,
                Expansion::Edge(_) => true,
            }) else {
                missing.push(lower);
                done.push(item);
                continue;
            };
            match expansion {
                Expansion::Through(middle) => {
                    pending.push(Item::Arc { from: middle, to });
                    pending.push(Item::Arc { from, to: middle });
                }
                Expansion::Edge(index) => {
                    let step = Step {
                        source: record.source,
                        edge: index,
                        upward,
                    };
                    done.push(Item::Edge(edge(records, step)));
                }
            }
        }
        self.items = done;
        missing.sort_unstable();
        missing.dedup();
        missing
    }

    /// The edges of the path, in order, once [`expand`](Self::expand) has nothing missing.
    ///
    /// # Panics
    ///
    /// If some arc is not unpacked yet.
    pub(crate) fn edges(self) -> Vec<E> {
        self.items
            .into_iter()
            .map(|item| match item {
                Item::Edge(edge) => edge,
                Item::Arc { .. } => panic!("the path is not unpacked yet"),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_via_expands_into_what_it_was_made_from() {
        assert_eq!(Via::edge(5).expansion(), Some(Expansion::Edge(5)));
        assert_eq!(Via::through(7).expansion(), Some(Expansion::Through(7)));
        assert_eq!(Via::NONE.expansion(), None);
        let edge = Via::edge((1 << 31) - 1);
        assert_eq!(bytemuck::cast::<u32, Via>(edge.to_bits()), edge);
    }

    /// A chain of vertices, each joined to the next by one arc of the same weight each way.
    struct Chain {
        heads: Vec<u32>,
        weight: u32,
    }

    impl Records for Chain {
        fn record(&self, vertex: u32) -> Option<Record<'_>> {
            let at = vertex as usize;
            let last = at + 1 == self.heads.len();
            let arcs = usize::from(!last);
            Some(Record {
                parent: if last { NO_PARENT } else { vertex + 1 },
                heads: &self.heads[at + 1..at + 1 + arcs],
                up: &std::slice::from_ref(&self.weight)[..arcs],
                down: &std::slice::from_ref(&self.weight)[..arcs],
                via_up: &[],
                via_down: &[],
                source: 0,
            })
        }
    }

    fn seed(vertex: u32) -> [Seed; 1] {
        [Seed { vertex, weight: 0 }]
    }

    #[test]
    fn a_path_longer_than_an_arc_can_say_is_still_a_path() {
        // Three arcs of 1,000 hours: more milliseconds than 32 bits count.
        let chain = Chain {
            heads: (0..4).collect(),
            weight: 3_600_000_000,
        };
        let found = search(&chain, &seed(0), &seed(3)).unwrap().unwrap();
        assert_eq!(found.weight, 3 * 3_600_000_000);
        assert_eq!(found.vertices, [0, 1, 2, 3]);
        // A matrix's reach stops where its 32 bits do.
        let reach = reach(&chain, 0, Direction::Forward).unwrap();
        assert_eq!(reach, [(0, 0), (1, 3_600_000_000)]);
    }

    #[test]
    fn a_closed_arc_is_no_path() {
        let chain = Chain {
            heads: (0..2).collect(),
            weight: CLOSED,
        };
        assert_eq!(search(&chain, &seed(0), &seed(1)).unwrap(), None);
    }

    #[test]
    fn a_path_a_record_does_not_hold_is_missing_rather_than_unpacked() {
        /// Vertex 1, with an arc to 2 that is what `via` says.
        struct One(Via);
        impl Records for One {
            fn record(&self, vertex: u32) -> Option<Record<'_>> {
                (vertex == 1).then_some(Record {
                    parent: 2,
                    heads: &[2],
                    up: &[5],
                    down: &[5],
                    via_up: std::slice::from_ref(&self.0),
                    via_down: std::slice::from_ref(&self.0),
                    source: 0,
                })
            }
        }
        let expand = |via: Via, to: u32| {
            Unpacking::new(&[1, to]).expand(&One(via), |_: &One, step: Step| step.edge)
        };
        assert!(expand(Via::edge(0), 2).is_empty());
        // An arc that is not there, one that is closed, and one through itself, which
        // unpacked would never end.
        assert_eq!(expand(Via::edge(0), 3), [1]);
        assert_eq!(expand(Via::NONE, 2), [1]);
        assert_eq!(expand(Via::through(1), 2), [1]);
        assert_eq!(expand(Via::through(0), 2), [0]);
    }
}
