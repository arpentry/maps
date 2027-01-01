//! Writing a routing archive for one profile.

use std::collections::{BTreeMap, BinaryHeap, HashMap};
use std::io::Write;
use std::path::Path;

use rayon::prelude::*;

use super::format::{
    Block, BlockBuilder, Directory, Header, Leaf, NONE, Page, Runs, SNAP_BUFFER, Span, Tile,
    TileEdge, TileKey,
};
use crate::Result;
use crate::graph::CLOSED;
use crate::hierarchy::{Customized, DOWN, UP};
use crate::order::Cell;
use crate::point::{self, Point};
use crate::search::{Expansion, Via};

/// How the archive is cut into blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The most vertices a leaf cell holds: a larger leaf means fewer, larger blocks at the
    /// ends of a route and along it.
    pub leaf: u32,
    /// About how many bytes of memory the top may take once read: the separators read
    /// when the archive is opened and kept for every route. The largest cells' go in first,
    /// each after its parent's, as long as they fit. A larger top means fewer pieces above
    /// a leaf, and more memory for every isolate that opens the archive.
    pub top: u64,
    /// About how many bytes of memory a piece may take once read: a block of the
    /// separators between the leaves and the top. Larger pieces mean fewer reads for a
    /// search and fewer rounds to unpack a path, and more bytes read for each.
    pub piece: u64,
    /// About how many bytes of memory a through block may take once read: what paths
    /// through a part of the graph unpack into. Larger ones mean fewer reads along a
    /// route, and more bytes read for each.
    pub through: u64,
    /// The web-mercator zoom of the snap tiles.
    pub zoom: u32,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            leaf: 2048,
            top: 8 << 20,
            piece: 1 << 20,
            through: 1 << 20,
            zoom: 14,
        }
    }
}

/// What was written, to judge a layout by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub vertices: u64,
    pub directory: u64,
    /// What the directory takes in memory once read and inflated: with the top, what an
    /// opened archive holds before any route is asked of it.
    pub directory_memory: u64,
    pub top: u64,
    /// What the top takes in memory once read and inflated.
    pub top_memory: u64,
    pub leaves: Blocks,
    /// The pieces that hold a vertex: one whose cells were all cut without a separator is
    /// not written.
    pub pieces: Blocks,
    /// The through blocks that hold a vertex: one no path passes is not written.
    pub through: Blocks,
    pub tiles: Blocks,
    /// The pages of the tile directory.
    pub pages: Blocks,
    pub climbs: Climbs,
    pub bytes: u64,
}

/// How many blocks of one kind were written, and how big.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Blocks {
    pub count: u64,
    pub bytes: u64,
    pub largest: u64,
}

impl Blocks {
    fn of(spans: impl IntoIterator<Item = Span>) -> Self {
        let mut summary = Blocks::default();
        for span in spans {
            summary.count += 1;
            summary.bytes += u64::from(span.length);
            summary.largest = summary.largest.max(u64::from(span.length));
        }
        summary
    }
}

/// What a search reads for one of its ends, over every leaf it could start in: the leaf
/// and the pieces above it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Climbs {
    pub leaves: u64,
    /// Blocks read, summed over the leaves, and the most for one.
    pub blocks: u64,
    pub most_blocks: u64,
    /// Bytes read, summed over the leaves, and the most for one.
    pub bytes: u64,
    pub most_bytes: u64,
}

impl Climbs {
    /// Over these leaves, each given as its first rank and where its block is.
    fn of(directory: &Directory, leaves: impl IntoIterator<Item = (u32, Span)>) -> Self {
        let mut climbs = Climbs::default();
        for (start, leaf) in leaves {
            let (mut blocks, mut bytes) = (0, 0);
            for span in std::iter::once(leaf).chain(directory.above(start)) {
                blocks += 1;
                bytes += u64::from(span.length);
            }
            climbs.leaves += 1;
            climbs.blocks += blocks;
            climbs.most_blocks = climbs.most_blocks.max(blocks);
            climbs.bytes += bytes;
            climbs.most_bytes = climbs.most_bytes.max(bytes);
        }
        climbs
    }
}

/// What a cell is in the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Small enough to be read whole, and its parent is not.
    Leaf,
    /// Inside a leaf: stored with it.
    Inside,
    /// Between the leaves and the top: its separator is stored in a piece.
    Middle,
    Top,
}

/// Writes the archive of the profile `customized` holds the weights of.
///
/// Every record is written once for the search: a leaf cell's in the leaf's block, a
/// separator's above the leaves in a *piece*, and the highest separators' in the top. A
/// piece is a connected part of the separator tree, as many levels of it as fit
/// [`Layout::piece`], every branch of them. So a search reads the leaf of each end and the
/// few pieces above it, which it knows before it starts: the snap tile an end was found in
/// names its leaf, and the directory the pieces above.
///
/// What a path unpacks into is written a second time, in *through* blocks. A path's arcs
/// are shortest paths between their ends, and so is everything they unpack into: of all
/// the arcs below the top, those some shortest path between two separator vertices takes
/// ([`through`]), a small part. A through block holds that part for a connected part of the
/// separator tree, leaves included, as much as fits [`Layout::through`]. So a route reads
/// whole only the leaves it starts and ends in, and for the country between a few through
/// blocks, each for many leaves.
///
/// # Panics
///
/// If the graph holds 2^32 vertices or more, or a block would be 4 GiB or more.
pub fn write(customized: &Customized<'_>, layout: Layout, path: &Path) -> Result<Summary> {
    let graph = customized.contracted.graph();
    let cells = &customized.contracted.order().cells;
    let bytes = |cell: usize| separator_bytes(customized, cell);
    let roles = roles(cells, layout, bytes);
    let marks = through(customized, cells, &roles);
    let plan = Plan::new(cells, &roles, layout, bytes, |cell| {
        through_bytes(customized, &marks, own(cells, &roles, cell))
    });
    let encoded = Encoded::new(customized, &plan, &marks);

    // Leaves, pieces and through blocks, each after those under it.
    let mut data = Data::default();
    let leaf_spans: Vec<Span> = (encoded.leaves.iter())
        .map(|leaf| data.place(leaf))
        .collect();
    let piece_spans = data.place_written(&encoded.pieces);
    let through_spans = data.place_written(&encoded.through);

    // A tile names the leaves its edges end in, so the tiles come after the leaves; and a
    // page names tiles, so the pages come last.
    let leaf_of = |rank: u32| {
        let index = (plan.leaves)
            .partition_point(|&leaf| cells[leaf].start <= rank)
            .checked_sub(1)?;
        let cell = cells[plan.leaves[index]];
        (rank < cell.end).then(|| Leaf {
            start: cell.start,
            end: cell.end,
            block: leaf_spans[index],
        })
    };
    let tiles = tiles(customized, layout.zoom, leaf_of);
    let tile_spans: Vec<(TileKey, Span)> = (tiles.iter())
        .map(|(key, tile)| (*key, data.place(tile)))
        .collect();
    let pages: Vec<(TileKey, Vec<u8>)> = tile_spans
        .chunk_by(|(a, _), (b, _)| a.page() == b.page())
        .map(|tiles| (tiles[0].0.page(), Page::encode(tiles)))
        .collect();
    let page_spans: Vec<(TileKey, Span)> = (pages.iter())
        .map(|(key, page)| (*key, data.place(page)))
        .collect();

    let directory = directory(
        cells,
        &roles,
        &plan,
        [&piece_spans, &through_spans],
        page_spans.clone(),
    );
    let leaves = plan.leaves.iter().zip(&leaf_spans);
    let climbs = Climbs::of(
        &directory,
        leaves.map(|(&leaf, &span)| (cells[leaf].start, span)),
    );
    let directory_memory = directory.size() as u64;
    let directory = directory.encode();
    let header = Header {
        profile: u32::try_from(customized.profile.index()).expect("three profiles"),
        vertices: u32::try_from(graph.vertices()).expect("fewer than 2^32 vertices"),
        zoom: layout.zoom,
        directory: directory.len() as u64,
        top: encoded.top.len() as u64,
    };
    data.write(path, [&header.encode(), &directory, &encoded.top])?;

    Ok(Summary {
        vertices: graph.vertices() as u64,
        directory: directory.len() as u64,
        directory_memory,
        top: encoded.top.len() as u64,
        top_memory: Block::memory(&encoded.top),
        leaves: Blocks::of(leaf_spans),
        pieces: Blocks::of(piece_spans.into_iter().flatten()),
        through: Blocks::of(through_spans.into_iter().flatten()),
        tiles: Blocks::of(tile_spans.into_iter().map(|(_, span)| span)),
        pages: Blocks::of(page_spans.into_iter().map(|(_, span)| span)),
        climbs,
        bytes: header.data() + data.length,
    })
}

/// The blocks of an archive, encoded: a leaf per leaf cell, then per piece and per through
/// block of the plan its block, `None` for one that holds no vertex and is not written.
struct Encoded {
    leaves: Vec<Vec<u8>>,
    pieces: Vec<Option<Vec<u8>>>,
    top: Vec<u8>,
    through: Vec<Option<Vec<u8>>>,
}

impl Encoded {
    /// `marks` are which way a path can take each arc ([`through`]).
    fn new(customized: &Customized<'_>, plan: &Plan, marks: &[u8]) -> Self {
        let hierarchy = customized.contracted.hierarchy();
        let cells = &customized.contracted.order().cells;
        let whole = |arc: usize| u8::from(open(customized, arc)) * (UP | DOWN);
        let encode = |ranges: &[(u32, u32)]| {
            let ranks = ranges.iter().flat_map(|&(start, end)| start..end);
            block(customized, ranks, whole).encode()
        };
        let leaves = (plan.leaves.par_iter())
            .map(|&leaf| encode(&[(cells[leaf].start, cells[leaf].end)]))
            .collect();
        // A piece whose cells were all cut without a separator holds nothing to read.
        let pieces = (plan.pieces.par_iter())
            .map(|piece| (!piece.is_empty()).then(|| encode(piece)))
            .collect();
        let through = (plan.through.par_iter())
            .map(|ranges| {
                // Only the vertices some path passes, each with only the arcs it takes.
                // Where none does there is no block: a part of the graph no road joins to
                // the rest is a leaf and a through block of its own, and the planet has
                // over a million.
                let ranks = ranges
                    .iter()
                    .flat_map(|&(start, end)| start..end)
                    .filter(|&rank| hierarchy.heads(rank).1.any(|arc| marks[arc] != 0));
                let block = block(customized, ranks, |arc| marks[arc]);
                (!block.ranges.is_empty()).then(|| block.encode())
            })
            .collect();
        Encoded {
            leaves,
            pieces,
            top: encode(&plan.top),
            through,
        }
    }
}

/// The data section of an archive as it is laid out: blocks, tiles and pages, each placed
/// right after the last, at an offset from the section's start.
#[derive(Default)]
struct Data<'a> {
    placed: Vec<&'a [u8]>,
    length: u64,
}

impl<'a> Data<'a> {
    /// Places `bytes` next, and says where.
    fn place(&mut self, bytes: &'a [u8]) -> Span {
        let length = u32::try_from(bytes.len()).expect("a block under 4 GiB");
        let span = Span {
            offset: self.length,
            length,
        };
        self.placed.push(bytes);
        self.length += u64::from(length);
        span
    }

    /// Places each of these blocks that was written, in order: `None` for one that was
    /// not.
    fn place_written(&mut self, blocks: &'a [Option<Vec<u8>>]) -> Vec<Option<Span>> {
        (blocks.iter())
            .map(|block| block.as_ref().map(|block| self.place(block)))
            .collect()
    }

    /// Writes the archive: its `head` -- the header, the directory and the top -- then
    /// the section. It is written beside `path` and moved there, so a reader sees the
    /// whole of it or none.
    fn write(&self, path: &Path, head: [&[u8]; 3]) -> Result<()> {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        let file = tempfile::NamedTempFile::new_in(parent)?;
        let mut writer = std::io::BufWriter::new(file);
        for bytes in head.iter().chain(&self.placed) {
            writer.write_all(bytes)?;
        }
        let file = writer
            .into_inner()
            .map_err(std::io::IntoInnerError::into_error)?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

/// What a reader keeps of where the blocks are, given where the pieces and the through
/// blocks were placed, `None` for one that was not written, and where the pages were.
///
/// It says of every rank which piece a search from it climbs through first, and which
/// through block a path through it unpacks into. Both are the same for all the ranks a
/// cell stores, and for cell after cell of a connected part of the separator tree, so
/// they are kept as runs of ranks.
fn directory(
    cells: &[Cell],
    roles: &[Role],
    plan: &Plan,
    [pieces, through]: [&[Option<Span>]; 2],
    pages: Vec<(TileKey, Span)>,
) -> Directory {
    // The number each block has among those written.
    let numbers = |spans: &[Option<Span>]| {
        let mut next = 0;
        let number = |span: &Option<Span>| {
            span.map_or(NONE, |_| {
                next += 1;
                next - 1
            })
        };
        spans.iter().map(number).collect::<Vec<u32>>()
    };
    let (piece_number, through_number) = (numbers(pieces), numbers(through));
    let holds = |cell: usize| cells[cell].separator < cells[cell].end;

    // For each cell, the piece that holds the nearest separator with a vertex at or above
    // it: its own, or where it was cut without one -- a part that fell apart into
    // components -- the one a cell above it has. Cells come children first, so a cell's
    // parent is settled when the cell is met in reverse.
    let mut nearest = vec![NONE; cells.len()];
    let mut above = vec![NONE; pieces.iter().flatten().count()];
    for cell in (0..cells.len()).rev() {
        let inherited = match cells[cell].parent {
            u32::MAX => NONE,
            parent => nearest[parent as usize],
        };
        nearest[cell] = match roles[cell] {
            Role::Top => NONE,
            Role::Middle if holds(cell) => {
                let own = piece_number[plan.piece_of[cell]];
                // The highest cells of a piece are those that say what is above it.
                if inherited != own {
                    debug_assert!(inherited == NONE || own < inherited);
                    above[own as usize] = inherited;
                }
                own
            }
            Role::Middle | Role::Leaf | Role::Inside => inherited,
        };
    }

    // The cells whose own ranks are stored apart, by first rank: every leaf, and every
    // cell above the leaves whose separator holds a vertex. Together they hold every rank
    // once.
    let mut stored: Vec<(u32, usize)> = (0..cells.len())
        .filter(|&cell| match roles[cell] {
            Role::Leaf => true,
            Role::Middle | Role::Top => holds(cell),
            Role::Inside => false,
        })
        .map(|cell| (own(cells, roles, cell).0, cell))
        .collect();
    stored.sort_unstable();
    let through_of = |cell: usize| match roles[cell] {
        Role::Top => NONE,
        _ => through_number[plan.through_of[cell]],
    };
    Directory {
        pieces: pieces.iter().flatten().copied().zip(above).collect(),
        piece_of: Runs::new(stored.iter().map(|&(start, cell)| (start, nearest[cell]))),
        through: through.iter().flatten().copied().collect(),
        through_of: Runs::new(
            stored
                .iter()
                .map(|&(start, cell)| (start, through_of(cell))),
        ),
        pages,
    }
}

/// Ranges of ranks as a block holds them: those that hold a vertex, ascending.
fn nonempty(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.retain(|&(start, end)| start < end);
    ranges.sort_unstable();
    ranges
}

/// The ranks whose records are a cell's own to store: a leaf's whole subtree, and above the
/// leaves a cell's separator.
fn own(cells: &[Cell], roles: &[Role], cell: usize) -> (u32, u32) {
    match roles[cell] {
        Role::Leaf => (cells[cell].start, cells[cell].end),
        _ => (cells[cell].separator, cells[cell].end),
    }
}

/// Which ranges of ranks each block holds.
struct Plan {
    /// The leaf cells, by first rank.
    leaves: Vec<usize>,
    /// The piece each middle cell's separator is stored in.
    piece_of: Vec<usize>,
    /// A piece comes after the pieces under it.
    pieces: Vec<Vec<(u32, u32)>>,
    /// The through block each leaf and each middle cell has its part in.
    through_of: Vec<usize>,
    /// A through block comes after those under it.
    through: Vec<Vec<(u32, u32)>>,
    top: Vec<(u32, u32)>,
}

impl Plan {
    /// Cuts the separator tree below the top twice: its middle into pieces, given about
    /// how many bytes each cell's separator takes, and its middle and leaves into through
    /// blocks, given about how many each cell's part in one takes.
    fn new(
        cells: &[Cell],
        roles: &[Role],
        layout: Layout,
        bytes: impl Fn(usize) -> u64,
        through_bytes: impl Fn(usize) -> u64,
    ) -> Self {
        let mut leaves: Vec<usize> = (0..cells.len())
            .filter(|&cell| roles[cell] == Role::Leaf)
            .collect();
        leaves.sort_by_key(|&cell| cells[cell].start);

        let ranges = |group_of: &[usize], count: usize| {
            let mut groups: Vec<Vec<(u32, u32)>> = vec![Vec::new(); count];
            for cell in (0..cells.len()).filter(|&cell| group_of[cell] != usize::MAX) {
                groups[group_of[cell]].push(own(cells, roles, cell));
            }
            groups.into_iter().map(nonempty).collect()
        };
        let middle = |cell: usize| roles[cell] == Role::Middle;
        let below = |cell: usize| matches!(roles[cell], Role::Middle | Role::Leaf);
        let (piece_of, count) = pack(cells, middle, bytes, layout.piece);
        let pieces = ranges(&piece_of, count);
        let (through_of, count) = pack(cells, below, through_bytes, layout.through);
        let through = ranges(&through_of, count);

        let top = (0..cells.len())
            .filter(|&cell| roles[cell] == Role::Top)
            .map(|cell| own(cells, roles, cell))
            .collect();
        Plan {
            leaves,
            piece_of,
            pieces,
            through_of,
            through,
            top: nonempty(top),
        }
    }
}

/// Cuts the cells that are `member`s, a forest within the separator tree, into connected
/// groups of about `budget` bytes, given about how many bytes each cell brings: the group
/// of each member, `usize::MAX` for the others, and how many groups there are. A group is
/// numbered after the groups under it.
///
/// From the leaves up: a cell joins the groups its children are in while they fit
/// together, and where they do not, its largest children are closed, each the root of a
/// group of its own. Filled from below, the many small cells share full groups, and it is
/// the few groups under the top that are left short.
fn pack(
    cells: &[Cell],
    member: impl Fn(usize) -> bool,
    bytes: impl Fn(usize) -> u64,
    budget: u64,
) -> (Vec<usize>, usize) {
    let parent = |cell: usize| {
        let parent = cells[cell].parent;
        (parent != u32::MAX && member(parent as usize)).then_some(parent as usize)
    };
    // Cells come children first, so a cell's children are settled when it is met.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); cells.len()];
    let mut open = vec![0u64; cells.len()];
    let mut root = vec![false; cells.len()];
    for cell in (0..cells.len()).filter(|&cell| member(cell)) {
        let mut joined = std::mem::take(&mut children[cell]);
        joined.sort_unstable_by_key(|&child| open[child]);
        let mut weight = bytes(cell) + joined.iter().map(|&child| open[child]).sum::<u64>();
        while weight > budget {
            let Some(largest) = joined.pop() else { break };
            root[largest] = true;
            weight -= open[largest];
        }
        open[cell] = weight;
        match parent(cell) {
            Some(parent) => children[parent].push(cell),
            None => root[cell] = true,
        }
    }

    // Numbered children first; then each cell joins the group of its parent, parents
    // first, unless it roots its own.
    let mut group_of = vec![usize::MAX; cells.len()];
    let mut count = 0;
    for cell in (0..cells.len()).filter(|&cell| root[cell]) {
        group_of[cell] = count;
        count += 1;
    }
    for cell in (0..cells.len()).rev() {
        if let Some(parent) = parent(cell).filter(|_| member(cell) && !root[cell]) {
            group_of[cell] = group_of[parent];
        }
    }
    (group_of, count)
}

/// The role of every cell, given about how many bytes of memory each cell's separator
/// takes once read.
///
/// Leaves are the largest cells that fit `layout.leaf`. Above them, the top takes the
/// largest cells first, each after its parent, while their separators fit `layout.top`;
/// the rest are middle cells.
fn roles(cells: &[Cell], layout: Layout, bytes: impl Fn(usize) -> u64) -> Vec<Role> {
    // Cells come children first, so a parent's role is known when walking them in reverse.
    let mut roles = vec![Role::Inside; cells.len()];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); cells.len()];
    let mut candidates = BinaryHeap::new();
    for index in (0..cells.len()).rev() {
        let cell = cells[index];
        let parent = (cell.parent != u32::MAX).then(|| roles[cell.parent as usize]);
        roles[index] = match parent {
            Some(Role::Leaf | Role::Inside) => Role::Inside,
            _ if cell.size() <= layout.leaf => Role::Leaf,
            _ => Role::Middle,
        };
        if roles[index] == Role::Middle {
            match parent {
                None => candidates.push((cell.size(), index)),
                Some(_) => children[cell.parent as usize].push(index),
            }
        }
    }
    let mut spent = 0u64;
    while let Some((_, cell)) = candidates.pop() {
        let cost = bytes(cell);
        if spent + cost > layout.top {
            continue;
        }
        spent += cost;
        roles[cell] = Role::Top;
        candidates.extend(
            children[cell]
                .iter()
                .map(|&child| (cells[child].size(), child)),
        );
    }
    roles
}

/// Whether a profile can take an arc either way. An arc it cannot is on none of its routes:
/// a search gains nothing through it, and no path unpacks into it. So its archive leaves it
/// out, which for a car is most of the arcs of a graph shared with walkers and cyclists.
fn open(customized: &Customized<'_>, arc: usize) -> bool {
    customized.metric.up[arc] != CLOSED || customized.metric.down[arc] != CLOSED
}

/// About how many bytes a cell's separator takes in a block once read: per rank, a word
/// for its parent and one for where its arcs start, and five for each arc its profile can
/// take.
fn separator_bytes(customized: &Customized<'_>, cell: usize) -> u64 {
    let cell = customized.contracted.order().cells[cell];
    let hierarchy = customized.contracted.hierarchy();
    (cell.separator..cell.end)
        .map(|rank| {
            let (_, arcs) = hierarchy.heads(rank);
            let open = arcs.filter(|&arc| open(customized, arc)).count() as u64;
            4 * (2 + 5 * open)
        })
        .sum()
}

/// Which way a path between two vertices above the leaves can take each arc, [`UP`],
/// [`DOWN`] or both: what a through block keeps.
///
/// A path a search finds is a shortest path, so each of its arcs is tight the way it is
/// taken, and so is each arc it unpacks into. The arcs whose lower end is in a leaf at an
/// end of the route are unpacked from that leaf, read whole. The others have their lower
/// end in a separator above the leaves: those, where tight, and everything they unpack
/// into, are all a route reads of the graph between its ends.
fn through(customized: &Customized<'_>, cells: &[Cell], roles: &[Role]) -> Vec<u8> {
    let Customized {
        contracted, metric, ..
    } = customized;
    let hierarchy = contracted.hierarchy();
    let mut above = vec![false; hierarchy.vertices()];
    for (cell, role) in cells.iter().zip(roles) {
        if matches!(role, Role::Middle | Role::Top) {
            above[cell.separator as usize..cell.end as usize].fill(true);
        }
    }
    let mut marks = vec![0u8; hierarchy.arcs()];
    // A middle vertex is lower than both ends of the arc it unpacks, so from the top down
    // an arc's marks are complete when it is met.
    for rank in (0..u32::try_from(hierarchy.vertices()).expect("fewer than 2^32 vertices")).rev() {
        let (heads, range) = hierarchy.heads(rank);
        for (offset, &head) in heads.iter().enumerate() {
            let arc = range.start + offset;
            if above[rank as usize] {
                marks[arc] |= metric.tight[arc];
            }
            // Up is rank → middle → head; down is head → middle → rank.
            if marks[arc] & UP != 0
                && let Some(Expansion::Through(middle)) = metric.via_up[arc].expansion()
            {
                marks[hierarchy.arc(middle, rank)] |= DOWN;
                marks[hierarchy.arc(middle, head)] |= UP;
            }
            if marks[arc] & DOWN != 0
                && let Some(Expansion::Through(middle)) = metric.via_down[arc].expansion()
            {
                marks[hierarchy.arc(middle, head)] |= DOWN;
                marks[hierarchy.arc(middle, rank)] |= UP;
            }
        }
    }
    marks
}

/// About how many bytes the marked arcs of some ranks take in a through block once read:
/// per vertex that has one, as [`separator_bytes`] counts, and three words for each point
/// of the edges they stand for, which is most of what a leaf's part takes.
fn through_bytes(customized: &Customized<'_>, marks: &[u8], (start, end): (u32, u32)) -> u64 {
    let Customized {
        contracted, metric, ..
    } = customized;
    let (graph, hierarchy) = (contracted.graph(), contracted.hierarchy());
    let points = |via: Via| match via.expansion() {
        Some(Expansion::Edge(edge)) => graph.shape(edge).len() as u64,
        _ => 0,
    };
    (start..end)
        .map(|rank| {
            let (mut arcs, mut shape) = (0, 0);
            for arc in hierarchy.heads(rank).1.filter(|&arc| marks[arc] != 0) {
                arcs += 1;
                shape += points(metric.via_up[arc]).max(points(metric.via_down[arc]));
            }
            if arcs == 0 {
                0
            } else {
                4 * (2 + 5 * arcs + 3 * shape)
            }
        })
        .sum()
}

/// The records of some ranks, ascending, with the edges their arcs stand for. `keep` says
/// which way each arc is kept, [`UP`], [`DOWN`], both, or neither, which leaves the arc
/// out; a way not kept unpacks into nothing.
fn block(
    customized: &Customized<'_>,
    ranks: impl Iterator<Item = u32>,
    keep: impl Fn(usize) -> u8,
) -> BlockBuilder {
    let Customized {
        contracted, metric, ..
    } = customized;
    let (graph, order, hierarchy) = (
        contracted.graph(),
        contracted.order(),
        contracted.hierarchy(),
    );
    let mut block = BlockBuilder {
        first: vec![0],
        ..BlockBuilder::default()
    };
    let mut edges: HashMap<u32, u32> = HashMap::new();
    for rank in ranks {
        match block.ranges.last_mut() {
            Some((_, end)) if *end == rank => *end += 1,
            _ => block.ranges.push((rank, rank + 1)),
        }
        block.parent.push(hierarchy.parent(rank));
        let (heads, range) = hierarchy.heads(rank);
        for (offset, &head) in heads.iter().enumerate() {
            let arc = range.start + offset;
            let kept = keep(arc);
            if kept == 0 {
                continue;
            }
            block.heads.push(head);
            block.up.push(metric.up[arc]);
            block.down.push(metric.down[arc]);
            // An edge is named by its index in the block, where its shape is stored.
            let mut local = |via: Via, way: u8| {
                if kept & way == 0 {
                    return Via::NONE;
                }
                let Some(Expansion::Edge(edge)) = via.expansion() else {
                    return via;
                };
                let next = u32::try_from(edges.len()).expect("fewer than 2^31 edges");
                Via::edge(*edges.entry(edge).or_insert_with(|| {
                    let (shape, heights) = (graph.shape(edge), graph.heights(edge));
                    block.lengths.push(graph.length(edge));
                    // From the arc's lower end to its higher.
                    if order.rank[graph.edges()[edge as usize].tail as usize] == rank {
                        block
                            .shapes
                            .push(shape.iter().copied(), heights.iter().copied());
                    } else {
                        block
                            .shapes
                            .push(shape.iter().rev().copied(), heights.iter().rev().copied());
                    }
                    next
                }))
            };
            let (up, down) = (
                local(metric.via_up[arc], UP),
                local(metric.via_down[arc], DOWN),
            );
            block.via_up.push(up);
            block.via_down.push(down);
        }
        block
            .first
            .push(u32::try_from(block.heads.len()).expect("fewer than 2^32 arcs"));
    }
    block
}

/// The snap tiles: every edge a route may start or end on, in every tile its shape passes
/// within [`SNAP_BUFFER`] of, each tile with the leaves its edges end in, which `leaf_of`
/// finds by rank. They come page after page of the tile directory, ascending by key within
/// a page: a page's tiles are written together.
fn tiles(
    customized: &Customized<'_>,
    zoom: u32,
    leaf_of: impl Fn(u32) -> Option<Leaf> + Sync,
) -> Vec<(TileKey, Vec<u8>)> {
    let (graph, order) = (customized.contracted.graph(), customized.contracted.order());
    let profile = customized.profile;
    let mut members: BTreeMap<TileKey, Vec<u32>> = BTreeMap::new();
    for edge in 0..u32::try_from(graph.edges().len()).expect("fewer than 2^32 edges") {
        if !graph.is_snappable(edge, profile) {
            continue;
        }
        let mut keys: Vec<TileKey> = Vec::new();
        for pair in graph.shape(edge).windows(2) {
            let (a, b) = buffered(pair[0], pair[1], zoom);
            for x in a.x.min(b.x)..=a.x.max(b.x) {
                for y in a.y.min(b.y)..=a.y.max(b.y) {
                    keys.push(TileKey { x, y });
                }
            }
        }
        keys.sort_unstable();
        keys.dedup();
        for key in keys {
            members.entry(key).or_default().push(edge);
        }
    }
    let mut tiles: Vec<(TileKey, Vec<u8>)> = members
        .into_par_iter()
        .map(|(key, edges)| {
            let mut tile = Tile {
                edges: Vec::with_capacity(edges.len()),
                ..Tile::default()
            };
            for edge in edges {
                let ends = graph.edges()[edge as usize];
                let weights = graph.weights(edge, profile);
                let (tail, head) = (
                    order.rank[ends.tail as usize],
                    order.rank[ends.head as usize],
                );
                tile.edges.push(TileEdge {
                    edge,
                    tail,
                    head,
                    forward: weights.forward,
                    backward: weights.backward,
                    length: graph.length(edge),
                    class: graph.class(edge),
                });
                tile.shapes.push(
                    graph.shape(edge).iter().copied(),
                    graph.heights(edge).iter().copied(),
                );
                tile.leaves
                    .extend([tail, head].into_iter().filter_map(&leaf_of));
            }
            tile.leaves.sort_unstable_by_key(|leaf| leaf.start);
            tile.leaves.dedup();
            (key, tile.encode())
        })
        .collect();
    tiles.sort_unstable_by_key(|(key, _)| (key.page(), *key));
    tiles
}

/// The tiles at the corners of a segment's bounding box grown by [`SNAP_BUFFER`].
fn buffered(a: Point, b: Point, zoom: u32) -> (TileKey, TileKey) {
    let lat = (a.lat().abs().max(b.lat().abs()) + 0.01).to_radians();
    let dlat = SNAP_BUFFER / point::METRES_PER_DEGREE;
    let dlon = dlat / lat.cos();
    let corner = |lon: f64, lat: f64| TileKey::containing(Point::from_degrees(lon, lat), zoom);
    (
        corner(a.lon().min(b.lon()) - dlon, a.lat().max(b.lat()) + dlat),
        corner(a.lon().max(b.lon()) + dlon, a.lat().min(b.lat()) - dlat),
    )
}
