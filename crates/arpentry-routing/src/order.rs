//! A nested dissection of the graph: the order the hierarchy contracts in, and the tree of
//! cells the archive is laid out by.
//!
//! The graph is cut in two along a small separator, each half is cut again, and so on down
//! to a few dozen vertices. Numbering the vertices so that each separator comes after the
//! two halves it splits gives the contraction order of a customizable contraction hierarchy
//! (Dibbelt, Strasser and Wagner): every vertex's upward neighbours lie in its own
//! separator or in the separators above it, so a search from a vertex climbs the tree and
//! nothing else. Numbered in post-order, every subtree is a range of ranks, which is what
//! lets the archive address a cell by two numbers.
//!
//! A cut is found by Inertial Flow (Schild and Sommer): sort the vertices along a line,
//! take the first quarter as sources and the last as sinks, and find a minimum cut between
//! them with a max-flow. Four lines are tried and the smallest cut kept. A part that falls
//! apart into components is split there, for free.

use rayon::prelude::*;

use crate::graph::Graph;

/// A part of the graph no longer worth cutting: its vertices are ordered among themselves.
const LEAF: usize = 24;
/// The share of a part taken as sources, and as sinks: no side of a cut is smaller.
const BALANCE: f64 = 0.25;
/// Below this size a part is cut on one thread; the overhead of four is not repaid.
const PARALLEL: usize = 20_000;

/// A cell of the separator tree, in rank space: its subtree holds the ranks
/// `start..end`, of which `separator..end` are its own separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// The cell this one was cut out of, or `u32::MAX` for the root.
    pub parent: u32,
    /// How many cuts lie above it: zero for the root.
    pub depth: u32,
    pub start: u32,
    pub separator: u32,
    pub end: u32,
}

impl Cell {
    /// How many vertices the cell's subtree holds.
    #[must_use]
    pub fn size(&self) -> u32 {
        self.end - self.start
    }
}

/// The order of the vertices and the separator tree it came from.
#[derive(Debug)]
pub struct Order {
    /// The rank of each vertex.
    pub rank: Vec<u32>,
    /// The vertex at each rank.
    pub vertex: Vec<u32>,
    /// The cells, children before parents: the root is last.
    pub cells: Vec<Cell>,
}

impl Order {
    /// Dissects a graph over all its edges, whatever profile may take them: one order serves
    /// every profile.
    #[must_use]
    pub fn new(graph: &Graph) -> Self {
        let root = Part::of(graph);
        let piece = dissect(root);
        let mut order = Order {
            rank: vec![u32::MAX; graph.vertices()],
            vertex: Vec::with_capacity(graph.vertices()),
            cells: Vec::new(),
        };
        order.number(&piece, 0);
        order
    }

    /// Ranks a piece's subtree in post-order and appends its cells, returning the index of
    /// the piece's own.
    fn number(&mut self, piece: &Piece, depth: u32) -> u32 {
        let start = rank(self.vertex.len());
        let children: Vec<u32> = piece
            .children
            .iter()
            .map(|child| self.number(child, depth + 1))
            .collect();
        let separator = rank(self.vertex.len());
        for &vertex in &piece.separator {
            self.rank[vertex as usize] = rank(self.vertex.len());
            self.vertex.push(vertex);
        }
        let index = rank(self.cells.len());
        self.cells.push(Cell {
            parent: u32::MAX,
            depth,
            start,
            separator,
            end: rank(self.vertex.len()),
        });
        for child in children {
            self.cells[child as usize].parent = index;
        }
        index
    }
}

fn rank(index: usize) -> u32 {
    u32::try_from(index).expect("fewer than 2^32 vertices")
}

/// A cut of the graph: the separator, ordered last, and the parts it splits.
#[derive(Debug)]
struct Piece {
    separator: Vec<u32>,
    children: Vec<Piece>,
}

/// An induced subgraph with its own numbering: undirected, without loops or repeated edges.
#[derive(Debug)]
struct Part {
    /// The graph's vertex behind each of the part's.
    ids: Vec<u32>,
    /// Positions on a plane: longitude scaled by the cosine of the latitude, and latitude.
    xy: Vec<[f64; 2]>,
    first: Vec<u32>,
    adjacent: Vec<u32>,
}

impl Part {
    fn of(graph: &Graph) -> Self {
        let n = graph.vertices();
        let scale = graph
            .points()
            .first()
            .map_or(1.0, |point| point.lat().to_radians().cos());
        let mut pairs: Vec<(u32, u32)> = graph
            .edges()
            .iter()
            .filter(|edge| edge.tail != edge.head)
            .flat_map(|edge| [(edge.tail, edge.head), (edge.head, edge.tail)])
            .collect();
        pairs.par_sort_unstable();
        pairs.dedup();
        let mut first = vec![0u32; n + 1];
        for &(tail, _) in &pairs {
            first[tail as usize + 1] += 1;
        }
        for vertex in 0..n {
            first[vertex + 1] += first[vertex];
        }
        Part {
            ids: (0..rank(n)).collect(),
            xy: graph
                .points()
                .iter()
                .map(|point| [point.lon() * scale, point.lat()])
                .collect(),
            first,
            adjacent: pairs.into_iter().map(|(_, head)| head).collect(),
        }
    }

    fn len(&self) -> usize {
        self.ids.len()
    }

    fn neighbours(&self, vertex: u32) -> &[u32] {
        &self.adjacent
            [self.first[vertex as usize] as usize..self.first[vertex as usize + 1] as usize]
    }

    /// The subgraph induced by some of the part's vertices, renumbered in the order given.
    fn induce(&self, members: &[u32]) -> Part {
        let mut local = vec![u32::MAX; self.len()];
        for (index, &member) in members.iter().enumerate() {
            local[member as usize] = rank(index);
        }
        self.induced(members, &local)
    }

    /// The subgraph induced by `members`, given the number each has in it, by the part's
    /// own, and `u32::MAX` for every neighbour of a member that is not one.
    fn induced(&self, members: &[u32], local: &[u32]) -> Part {
        let mut first = Vec::with_capacity(members.len() + 1);
        let mut adjacent = Vec::new();
        first.push(0);
        for &member in members {
            adjacent.extend(
                self.neighbours(member)
                    .iter()
                    .map(|&neighbour| local[neighbour as usize])
                    .filter(|&neighbour| neighbour != u32::MAX),
            );
            first.push(rank(adjacent.len()));
        }
        Part {
            ids: members
                .iter()
                .map(|&member| self.ids[member as usize])
                .collect(),
            xy: members
                .iter()
                .map(|&member| self.xy[member as usize])
                .collect(),
            first,
            adjacent,
        }
    }

    /// The connected components, each as a list of the part's vertices.
    fn components(&self) -> Vec<Vec<u32>> {
        let mut seen = vec![false; self.len()];
        let mut components = Vec::new();
        for start in 0..self.len() {
            if seen[start] {
                continue;
            }
            seen[start] = true;
            let mut component = vec![rank(start)];
            let mut next = 0;
            while let Some(&vertex) = component.get(next) {
                next += 1;
                for &neighbour in self.neighbours(vertex) {
                    if !seen[neighbour as usize] {
                        seen[neighbour as usize] = true;
                        component.push(neighbour);
                    }
                }
            }
            components.push(component);
        }
        components
    }
}

fn dissect(part: Part) -> Piece {
    if part.len() <= LEAF {
        // Fewest neighbours first: what little fill a leaf makes, it makes late.
        let mut separator: Vec<u32> = (0..rank(part.len())).collect();
        separator.sort_by_key(|&vertex| part.neighbours(vertex).len());
        return Piece {
            separator: separator
                .into_iter()
                .map(|vertex| part.ids[vertex as usize])
                .collect(),
            children: Vec::new(),
        };
    }
    let components = part.components();
    if components.len() > 1 {
        // One numbering for all of them: a vertex's neighbours are in its own component,
        // so its place there is all a neighbour needs. A numbering per component would
        // be as long as the whole part each time, and the planet falls apart into
        // millions.
        let mut local = vec![u32::MAX; part.len()];
        for component in &components {
            for (index, &member) in component.iter().enumerate() {
                local[member as usize] = rank(index);
            }
        }
        return Piece {
            separator: Vec::new(),
            children: components
                .into_par_iter()
                .map(|component| dissect(part.induced(&component, &local)))
                .collect(),
        };
    }
    let cut = bisect(&part);
    let separator = cut
        .separator
        .iter()
        .map(|&vertex| part.ids[vertex as usize])
        .collect();
    let (left, right) = (part.induce(&cut.left), part.induce(&cut.right));
    drop(part);
    let (left, right) = rayon::join(|| dissect(left), || dissect(right));
    Piece {
        separator,
        children: vec![left, right],
    }
}

/// A vertex separator and the two sides it leaves.
#[derive(Debug)]
struct Cut {
    separator: Vec<u32>,
    left: Vec<u32>,
    right: Vec<u32>,
}

/// The smallest of the cuts along four lines, as a vertex separator.
fn bisect(part: &Part) -> Cut {
    let reverse = reverse_arcs(part);
    let lines = [[1.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, -1.0]];
    let flow = |line: &[f64; 2]| max_flow(part, &reverse, *line);
    let flows: Vec<(usize, Vec<bool>)> = if part.len() >= PARALLEL {
        lines.par_iter().map(flow).collect()
    } else {
        lines.iter().map(flow).collect()
    };
    let imbalance = |side: &[bool]| {
        let left = side.iter().filter(|&&on| on).count();
        left.abs_diff(side.len() - left)
    };
    let (_, side) = flows
        .into_iter()
        .min_by_key(|(cut, side)| (*cut, imbalance(side)))
        .expect("four lines");

    // Each cut edge leaves one end on either side; the separator is whichever set of ends
    // is smaller.
    let mut near = Vec::new();
    let mut far = Vec::new();
    for vertex in 0..rank(part.len()) {
        if !side[vertex as usize] {
            continue;
        }
        let mut cut = false;
        for &neighbour in part.neighbours(vertex) {
            if !side[neighbour as usize] {
                cut = true;
                far.push(neighbour);
            }
        }
        if cut {
            near.push(vertex);
        }
    }
    far.sort_unstable();
    far.dedup();
    let separator = if near.len() <= far.len() { near } else { far };
    let mut in_separator = vec![false; part.len()];
    for &vertex in &separator {
        in_separator[vertex as usize] = true;
    }
    let (left, right): (Vec<u32>, Vec<u32>) = (0..rank(part.len()))
        .filter(|&vertex| !in_separator[vertex as usize])
        .partition(|&vertex| side[vertex as usize]);
    Cut {
        separator,
        left,
        right,
    }
}

/// For each arc `u → v`, the index of the arc `v → u`.
fn reverse_arcs(part: &Part) -> Vec<u32> {
    let mut reverse = vec![0; part.adjacent.len()];
    for vertex in 0..rank(part.len()) {
        for arc in part.first[vertex as usize]..part.first[vertex as usize + 1] {
            let neighbour = part.adjacent[arc as usize];
            let back = part
                .neighbours(neighbour)
                .iter()
                .position(|&other| other == vertex)
                .expect("an undirected graph");
            reverse[arc as usize] = part.first[neighbour as usize] + rank(back);
        }
    }
    reverse
}

/// A minimum cut between the first and the last quarter of the vertices along `line`,
/// every edge of capacity one: its size, and the side of the sources. Dinic's algorithm,
/// whose phases are few on a unit-capacity graph.
fn max_flow(part: &Part, reverse: &[u32], line: [f64; 2]) -> (usize, Vec<bool>) {
    let n = part.len();
    let mut along: Vec<u32> = (0..rank(n)).collect();
    let key = |vertex: u32| {
        let [x, y] = part.xy[vertex as usize];
        x * line[0] + y * line[1]
    };
    along.sort_unstable_by(|&a, &b| key(a).total_cmp(&key(b)));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss,
        reason = "a quarter of a count of vertices"
    )]
    let terminals = ((n as f64 * BALANCE) as usize).max(1);
    let mut flow = Flow {
        part,
        reverse,
        sources: &along[..terminals],
        sink: vec![false; n],
        carried: vec![0; part.adjacent.len()],
        level: vec![u32::MAX; n],
        current: vec![0; n],
    };
    for &vertex in &along[n - terminals..] {
        flow.sink[vertex as usize] = true;
    }
    let mut total = 0;
    while flow.levels() {
        flow.current.copy_from_slice(&part.first[..n]);
        for &source in flow.sources {
            while flow.augment(source) {
                total += 1;
            }
        }
    }
    (total, flow.source_side())
}

/// The state of a max-flow between sets of vertices, every edge of capacity one.
struct Flow<'a> {
    part: &'a Part,
    reverse: &'a [u32],
    sources: &'a [u32],
    sink: Vec<bool>,
    /// The flow along each arc: one way, none, or the other way.
    carried: Vec<i8>,
    /// Each vertex's distance from the sources in the residual graph, `u32::MAX` where
    /// unreached or found to be a dead end.
    level: Vec<u32>,
    /// The arc each vertex resumes its search at, within a phase.
    current: Vec<u32>,
}

impl Flow<'_> {
    fn residual(&self, arc: u32) -> bool {
        self.carried[arc as usize] < 1
    }

    fn arcs(&self, vertex: u32) -> std::ops::Range<u32> {
        self.part.first[vertex as usize]..self.part.first[vertex as usize + 1]
    }

    /// Levels by breadth-first search from every source at once; whether a sink is reached.
    fn levels(&mut self) -> bool {
        self.level.fill(u32::MAX);
        let mut queue = Vec::with_capacity(self.sources.len());
        for &source in self.sources {
            self.level[source as usize] = 0;
            queue.push(source);
        }
        let mut reached = false;
        let mut next = 0;
        while let Some(&vertex) = queue.get(next) {
            next += 1;
            if self.sink[vertex as usize] {
                reached = true;
                continue;
            }
            for arc in self.arcs(vertex) {
                let neighbour = self.part.adjacent[arc as usize];
                if self.level[neighbour as usize] == u32::MAX && self.residual(arc) {
                    self.level[neighbour as usize] = self.level[vertex as usize] + 1;
                    queue.push(neighbour);
                }
            }
        }
        reached
    }

    /// Pushes one unit from `source` to a sink along increasing levels, if a path is left;
    /// a vertex found to lead nowhere is not tried again in this phase.
    fn augment(&mut self, source: u32) -> bool {
        let mut stack = vec![source];
        loop {
            let vertex = *stack.last().expect("the source at least");
            if self.sink[vertex as usize] {
                break;
            }
            let end = self.arcs(vertex).end;
            let mut advanced = false;
            while self.current[vertex as usize] < end {
                let arc = self.current[vertex as usize];
                let neighbour = self.part.adjacent[arc as usize];
                let level = self.level[neighbour as usize];
                if self.residual(arc)
                    && level != u32::MAX
                    && level == self.level[vertex as usize] + 1
                {
                    stack.push(neighbour);
                    advanced = true;
                    break;
                }
                self.current[vertex as usize] += 1;
            }
            if !advanced {
                self.level[vertex as usize] = u32::MAX;
                stack.pop();
                match stack.last() {
                    Some(&previous) => self.current[previous as usize] += 1,
                    None => return false,
                }
            }
        }
        for &vertex in &stack[..stack.len() - 1] {
            let arc = self.current[vertex as usize];
            self.carried[arc as usize] += 1;
            self.carried[self.reverse[arc as usize] as usize] -= 1;
        }
        true
    }

    /// What the sources still reach through unsaturated arcs: their side of the cut.
    fn source_side(&self) -> Vec<bool> {
        let mut side = vec![false; self.part.len()];
        let mut queue: Vec<u32> = self.sources.to_vec();
        for &source in self.sources {
            side[source as usize] = true;
        }
        let mut next = 0;
        while let Some(&vertex) = queue.get(next) {
            next += 1;
            for arc in self.arcs(vertex) {
                let neighbour = self.part.adjacent[arc as usize];
                if !side[neighbour as usize] && self.residual(arc) {
                    side[neighbour as usize] = true;
                    queue.push(neighbour);
                }
            }
        }
        side
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::tests::grid;

    #[test]
    fn every_vertex_has_one_rank_and_every_cell_is_a_range() {
        let graph = grid(20);
        let order = Order::new(&graph);
        let mut ranks = order.rank.clone();
        ranks.sort_unstable();
        assert_eq!(ranks, (0..400).collect::<Vec<_>>());
        for (vertex, &rank) in order.rank.iter().enumerate() {
            assert_eq!(order.vertex[rank as usize] as usize, vertex);
        }
        let root = order.cells.last().unwrap();
        assert_eq!((root.start, root.end, root.parent), (0, 400, u32::MAX));
        for cell in &order.cells {
            assert!(cell.start <= cell.separator && cell.separator <= cell.end);
            if cell.parent != u32::MAX {
                let parent = order.cells[cell.parent as usize];
                assert!(parent.start <= cell.start && cell.end <= parent.separator);
            }
        }
    }

    #[test]
    fn a_grid_is_cut_along_a_line_of_its_side() {
        let graph = grid(20);
        let order = Order::new(&graph);
        let root = order.cells.last().unwrap();
        assert_eq!(root.end - root.separator, 20);
    }
}
