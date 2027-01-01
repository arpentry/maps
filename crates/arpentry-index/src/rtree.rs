//! An R-tree that can be changed after it is built.
//!
//! Ported from `rtree.c` of [rtree.c](https://github.com/tidwall/rtree.c), by Joshua J Baker
//! (MIT), and changed since: [`RTree`] says how.

use crate::Rect;

/// Entries per node.
///
/// The number the C implementation this follows settles on, and the reason its search is
/// fast: a node's rectangles sit next to each other, so testing all sixty-four is a linear
/// pass over a few cache lines rather than sixty-four pointer chases. Larger nodes make the
/// tree shallower and each visit longer; this is the balance that measured best there.
const CAPACITY: usize = 64;

/// A spatial index of rectangles, built by inserting and changed by removing.
///
/// This is the index for the middle of a pipeline, where what is indexed is still being
/// decided: joining one layer against another, finding what a geometry touches, dropping
/// what has been consumed. It lives in memory and is rebuilt rather than reopened. An index
/// that is built once and then only read is better served by a packed one, which can be
/// written to a file and mapped.
///
/// # Design
///
/// The structure follows Joshua Baker's [`rtree.c`](https://github.com/tidwall/rtree.c)
/// (MIT), because its choices are the ones that make a plain R-tree fast without making it
/// complicated:
///
/// - **Choosing a subtree** takes the first child that already covers the rectangle, and
///   falls back to the child whose area grows least. The first test is what makes bulk
///   insertion of ordered data cheap; the second is the classic rule, and only pays when
///   the first fails.
/// - **Splitting** cuts along the axis the node is longest on, and sends each entry to the
///   edge it lies nearer to -- not to a midpoint. An entry touching the low edge cannot be
///   nearer the high one, so the left node always keeps at least one entry, and the one case
///   the rule leaves empty, an all-left split, is fixed by moving the entry nearest the high
///   edge. No quadratic seed search, no minimum fill to enforce.
/// - **Removing** frees a node only when it empties, and recomputes a covering rectangle
///   only when the rectangle removed was touching its boundary. A rectangle strictly inside
///   contributed nothing to the cover, so nothing above it can change.
///
/// # Departures
///
/// Nodes live in one vector and refer to each other by index rather than by pointer, which
/// keeps them together in memory and keeps this crate free of `unsafe`. The C tree's
/// copy-on-write clone is gone with the reference counts it needed: [`Clone`] here copies
/// the vector, which is one allocation and a memory copy rather than a shared root. The
/// item clone and free callbacks are gone too -- in Rust, ownership of `T` says all of it.
///
/// # Example
///
/// ```
/// # use arpentry_index::{RTree, Rect};
/// let mut index = RTree::new();
/// index.insert(Rect::new([6.6, 46.5], [6.7, 46.6]), "Lausanne");
/// index.insert(Rect::point([7.4, 46.9]), "Bern");
///
/// let found: Vec<_> = index
///     .search(Rect::new([6.0, 46.0], [7.0, 47.0]))
///     .map(|(_, city)| *city)
///     .collect();
/// assert_eq!(found, ["Lausanne"]);
/// ```
#[derive(Clone)]
pub struct RTree<T> {
    /// Every node, referred to by its index. Removing a node leaves a hole for the next.
    nodes: Vec<Node<T>>,
    free: Vec<u32>,
    root: Option<u32>,
    /// The rectangle covering everything, kept in step so that it never has to be computed.
    rect: Rect,
    len: usize,
    height: usize,
}

impl<T> RTree<T> {
    /// An empty index.
    #[must_use]
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            root: None,
            rect: Rect::point([0.0, 0.0]),
            len: 0,
            height: 0,
        }
    }

    /// Adds a value under the rectangle it occupies.
    ///
    /// The same rectangle may be added any number of times, and two values may share one.
    pub fn insert(&mut self, rect: Rect, value: T) {
        let mut pending = value;
        loop {
            let root = if let Some(root) = self.root {
                root
            } else {
                let root = self.new_node(NodeKind::Leaf);
                self.root = Some(root);
                self.rect = rect;
                self.height = 1;
                root
            };
            let Some(returned) = self.try_insert(root, rect, pending) else {
                self.rect.expand(rect);
                self.len += 1;
                return;
            };
            // The root had no room. Split it under a new root and try again; the value has
            // not been placed, so nothing is lost by going round twice.
            pending = returned;
            let right = self.split(root, self.rect);
            let left_rect = self.covering(root);
            let right_rect = self.covering(right);
            let new_root = self.new_node(NodeKind::Branch);
            self.push(new_root, left_rect, Entry::Child(root));
            self.push(new_root, right_rect, Entry::Child(right));
            self.root = Some(new_root);
            self.height += 1;
        }
    }

    /// The values whose rectangles meet the query, in no particular order.
    ///
    /// Nothing is collected: the walk holds a stack of the nodes it still has to visit, so
    /// a caller that wants the first match, or the first ten, pays for those alone.
    #[must_use]
    pub fn search(&self, rect: Rect) -> Search<'_, T> {
        self.walk(Some(rect))
    }

    /// Every value in the index, in no particular order.
    #[must_use]
    pub fn iter(&self) -> Search<'_, T> {
        self.walk(None)
    }

    /// A walk from the root, bounded by a query or over everything.
    fn walk(&self, query: Option<Rect>) -> Search<'_, T> {
        // The walk holds one frame per level and never more, so the height is the exact
        // capacity: a query that matches nothing then costs one allocation rather than the
        // handful a growing stack would take on the way down.
        let mut stack = Vec::with_capacity(self.height + 1);
        stack.extend(self.root.map(|root| (root, 0)));
        Search {
            tree: self,
            query,
            stack,
        }
    }

    /// The number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the index holds nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The rectangle covering everything in the index, or `None` while it is empty.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        (!self.is_empty()).then_some(self.rect)
    }

    /// The number of levels, which is one for a tree that is a single leaf.
    #[must_use]
    pub fn height(&self) -> usize {
        self.height
    }

    /// Places a value in a subtree, or hands it back when the subtree has no room for it.
    ///
    /// Returning the value rather than a flag is what makes the retry above safe: a full
    /// node never takes ownership, so there is no half-completed insertion to undo.
    fn try_insert(&mut self, node: u32, rect: Rect, value: T) -> Option<T> {
        if self.node(node).is_leaf() {
            if self.node(node).len() == CAPACITY {
                return Some(value);
            }
            self.push(node, rect, Entry::Value(value));
            return None;
        }

        let index = self.choose(node, rect);
        let child = self.node(node).child(index);
        let Some(value) = self.try_insert(child, rect, value) else {
            self.node_mut(node).rects[index].expand(rect);
            return None;
        };

        // The child is full. This node splits it, unless it is full itself, in which case
        // the split has to happen further up first.
        if self.node(node).len() == CAPACITY {
            return Some(value);
        }
        let child_rect = self.node(node).rects[index];
        let right = self.split(child, child_rect);
        self.node_mut(node).rects[index] = self.covering(child);
        let right_rect = self.covering(right);
        self.push(node, right_rect, Entry::Child(right));
        self.try_insert(node, rect, value)
    }

    /// The child a rectangle should go into.
    fn choose(&self, node: u32, rect: Rect) -> usize {
        // A child that already covers the rectangle grows by nothing, so take the first one
        // found rather than compare them all. Data arriving in spatial order hits this.
        if let Some(index) = self.node(node).rects.iter().position(|r| r.contains(rect)) {
            return index;
        }
        let mut best = 0;
        let mut least = f64::INFINITY;
        for (index, child) in self.node(node).rects.iter().enumerate() {
            let enlargement = child.union(rect).area() - child.area();
            if enlargement < least {
                least = enlargement;
                best = index;
            }
        }
        best
    }

    /// Moves part of a full node into a new sibling, and returns it.
    ///
    /// `rect` is the rectangle covering the node, which the caller already holds.
    fn split(&mut self, node: u32, rect: Rect) -> u32 {
        let axis = rect.largest_axis();
        let right = self.new_node(self.node(node).kind());

        // Send each entry to the edge it lies nearer to. Moving an entry swaps the last one
        // into its place, so the same index is examined again.
        let mut index = 0;
        while index < self.node(node).len() {
            let entry = self.node(node).rects[index];
            let to_low = entry.min[axis] - rect.min[axis];
            let to_high = rect.max[axis] - entry.max[axis];
            if to_high < to_low {
                self.move_entry(node, index, right);
            } else {
                index += 1;
            }
        }

        // Every entry stayed: the one touching the low edge always does, since nothing can
        // be nearer the high edge than the low one it sits on. Give the sibling the entry
        // that reaches nearest the high edge, so that neither node is empty.
        if self.node(right).len() == 0 {
            let mut best = 0;
            let mut nearest = f64::INFINITY;
            for (index, entry) in self.node(node).rects.iter().enumerate() {
                let to_high = rect.max[axis] - entry.max[axis];
                if to_high < nearest {
                    nearest = to_high;
                    best = index;
                }
            }
            self.move_entry(node, best, right);
        }
        right
    }

    /// The rectangle covering a node's entries.
    fn covering(&self, node: u32) -> Rect {
        self.node(node)
            .rects
            .iter()
            .copied()
            .reduce(Rect::union)
            .unwrap_or(Rect::point([0.0, 0.0]))
    }

    fn push(&mut self, node: u32, rect: Rect, entry: Entry<T>) {
        let node = self.node_mut(node);
        node.rects.push(rect);
        match (&mut node.kind, entry) {
            (Kind::Branch(children), Entry::Child(child)) => children.push(child),
            (Kind::Leaf(values), Entry::Value(value)) => values.push(value),
            _ => unreachable!("a branch holds children and a leaf holds values"),
        }
    }

    /// Takes an entry out of a node, filling its place with the last one.
    fn take(&mut self, node: u32, index: usize) -> (Rect, Entry<T>) {
        let node = self.node_mut(node);
        let rect = node.rects.swap_remove(index);
        let entry = match &mut node.kind {
            Kind::Branch(children) => Entry::Child(children.swap_remove(index)),
            Kind::Leaf(values) => Entry::Value(values.swap_remove(index)),
        };
        (rect, entry)
    }

    fn move_entry(&mut self, from: u32, index: usize, into: u32) {
        let (rect, entry) = self.take(from, index);
        self.push(into, rect, entry);
    }

    fn new_node(&mut self, kind: NodeKind) -> u32 {
        let node = Node {
            rects: Vec::with_capacity(CAPACITY),
            kind: match kind {
                NodeKind::Leaf => Kind::Leaf(Vec::with_capacity(CAPACITY)),
                NodeKind::Branch => Kind::Branch(Vec::with_capacity(CAPACITY)),
            },
        };
        if let Some(index) = self.free.pop() {
            self.nodes[index as usize] = node;
            index
        } else {
            self.nodes.push(node);
            u32::try_from(self.nodes.len() - 1).expect("fewer than four billion nodes")
        }
    }

    /// Marks a node's slot reusable. Only ever called on a node with no entries.
    fn free_node(&mut self, node: u32) {
        debug_assert_eq!(self.node(node).len(), 0, "a node is freed once it empties");
        self.free.push(node);
    }

    fn node(&self, index: u32) -> &Node<T> {
        &self.nodes[index as usize]
    }

    fn node_mut(&mut self, index: u32) -> &mut Node<T> {
        &mut self.nodes[index as usize]
    }
}

impl<T: PartialEq> RTree<T> {
    /// Removes one value stored under exactly this rectangle, and says whether it found one.
    ///
    /// The rectangle must be the one the value was inserted with, compared as it stands
    /// rather than by overlap: an index holds many rectangles that cover a given one, and
    /// only the caller knows which of them it meant.
    pub fn remove(&mut self, rect: Rect, value: &T) -> bool {
        let Some(root) = self.root else {
            return false;
        };
        let (removed, shrunk) = self.remove_from(root, self.rect, rect, value);
        if !removed {
            return false;
        }
        self.len -= 1;
        if self.len == 0 {
            self.free_node(root);
            self.root = None;
            self.height = 0;
            return true;
        }
        // A branch left with one child is a level that no longer divides anything.
        let mut root = root;
        while !self.node(root).is_leaf() && self.node(root).len() == 1 {
            let (_, entry) = self.take(root, 0);
            let Entry::Child(child) = entry else {
                unreachable!("a branch holds children")
            };
            self.free_node(root);
            root = child;
            self.height -= 1;
        }
        self.root = Some(root);
        if shrunk.is_some() {
            // Recomputed here rather than taken from the walk: collapsing may have made a
            // different node the root.
            self.rect = self.covering(root);
        }
        true
    }

    /// Removes a value from a subtree.
    ///
    /// Returns whether it was found, and the node's new covering rectangle when removal made
    /// it smaller. The caller owns that rectangle -- it is the one stored beside this node
    /// in its parent -- so handing it back is how the shrink travels up.
    fn remove_from(
        &mut self,
        node: u32,
        node_rect: Rect,
        rect: Rect,
        value: &T,
    ) -> (bool, Option<Rect>) {
        if self.node(node).is_leaf() {
            let found = {
                let leaf = self.node(node);
                let Kind::Leaf(values) = &leaf.kind else {
                    unreachable!("a leaf holds values")
                };
                leaf.rects
                    .iter()
                    .zip(values)
                    .position(|(held, other)| *held == rect && other == value)
            };
            let Some(index) = found else {
                return (false, None);
            };
            self.take(node, index);
            // Only a rectangle that reached the boundary can have been holding it out.
            let shrunk = rect.on_edge(node_rect).then(|| self.covering(node));
            return (true, shrunk);
        }

        for index in 0..self.node(node).len() {
            let child_rect = self.node(node).rects[index];
            if !child_rect.contains(rect) {
                continue;
            }
            let child = self.node(node).child(index);
            let (removed, shrunk) = self.remove_from(child, child_rect, rect, value);
            if !removed {
                continue;
            }
            if self.node(child).len() == 0 {
                self.take(node, index);
                self.free_node(child);
                return (true, Some(self.covering(node)));
            }
            let Some(shrunk) = shrunk else {
                return (true, None);
            };
            self.node_mut(node).rects[index] = shrunk;
            // The child shrank, but this node only shrinks with it if the child was what
            // held its boundary out.
            let shrunk = (shrunk != child_rect).then(|| self.covering(node));
            return (true, shrunk);
        }
        (false, None)
    }
}

impl<T> Default for RTree<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> std::fmt::Debug for RTree<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RTree")
            .field("len", &self.len)
            .field("height", &self.height)
            .field("bounds", &self.bounds())
            .finish_non_exhaustive()
    }
}

/// A walk over the values a query reaches.
///
/// The stack holds the nodes still to visit and how far each has been examined, so the walk
/// resumes where it left off and never visits a node twice.
pub struct Search<'a, T> {
    tree: &'a RTree<T>,
    /// The query, or `None` to visit everything.
    query: Option<Rect>,
    stack: Vec<(u32, usize)>,
}

impl<T> std::fmt::Debug for Search<'_, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Search")
            .field("query", &self.query)
            .field("pending", &self.stack.len())
            .finish_non_exhaustive()
    }
}

impl<'a, T> Iterator for Search<'a, T> {
    type Item = (Rect, &'a T);

    fn next(&mut self) -> Option<Self::Item> {
        // The tree outlives the walk, so a node borrowed from it is not a borrow of `self`
        // and the stack stays free to change while one is in hand.
        let tree = self.tree;
        while let Some((index, entry)) = self.stack.pop() {
            let node = tree.node(index);
            let Some(&rect) = node.rects.get(entry) else {
                continue;
            };
            // Come back to this node at its next entry.
            self.stack.push((index, entry + 1));
            if self.query.is_some_and(|query| !query.intersects(rect)) {
                continue;
            }
            match &node.kind {
                Kind::Branch(children) => self.stack.push((children[entry], 0)),
                Kind::Leaf(values) => return Some((rect, &values[entry])),
            }
        }
        None
    }
}

impl<'a, T> IntoIterator for &'a RTree<T> {
    type Item = (Rect, &'a T);
    type IntoIter = Search<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// A node's entries: children if it is a branch, values if it is a leaf.
#[derive(Clone)]
enum Kind<T> {
    Branch(Vec<u32>),
    Leaf(Vec<T>),
}

/// Which of the two a node is, when there is nothing to put in it yet.
#[derive(Clone, Copy)]
enum NodeKind {
    Branch,
    Leaf,
}

/// One entry, in transit between nodes.
enum Entry<T> {
    Child(u32),
    Value(T),
}

#[derive(Clone)]
struct Node<T> {
    /// One rectangle per entry, together, so that testing them all is one pass over memory.
    rects: Vec<Rect>,
    kind: Kind<T>,
}

impl<T> Node<T> {
    fn len(&self) -> usize {
        self.rects.len()
    }

    fn is_leaf(&self) -> bool {
        matches!(self.kind, Kind::Leaf(_))
    }

    fn kind(&self) -> NodeKind {
        match self.kind {
            Kind::Branch(_) => NodeKind::Branch,
            Kind::Leaf(_) => NodeKind::Leaf,
        }
    }

    fn child(&self, index: usize) -> u32 {
        match &self.kind {
            Kind::Branch(children) => children[index],
            Kind::Leaf(_) => unreachable!("a leaf has no children"),
        }
    }
}
