# Routing

An investigation, with propositions. It asks whether a road router like GraphHopper can run
in a Worker over a graph that lives in an immutable archive on R2, reading only the part of
the graph a query needs, and proposes how. Numbers from the literature name their source
(listed at the end), and numbers that are estimates say so. A proof of concept was built on
2026-10-07 in `crates/arpentry-routing`. §10 reports what it measured on the Swiss extract
and what those measurements changed in the proposition.

**Where it stands.** The router is deployed. The routes Worker (`apps/routes`) answers from
the planet's car archive, in version 7 of the format (§12), built from Overture Maps'
segments (§13). A bike's and a walker's archives can be built and asked from the command
line, and are not served. Turn restrictions, barriers and ferries are not read. §2 to §9 are
the proposition as it was argued, and §10 to §13 a record in the order things were built: a
version, a key or a limit named there is the one of its date.
`crates/arpentry-routing/src/archive/mod.rs` describes the archive as it is now.

## 1. The question

Tiles (`docs/serving.md`) and search (`docs/search.md`) already answer from archives on R2
through a Worker, with the generation in every URL and nothing to keep running. A router
that worked the same way would need no server either. It could not hold the graph:
an isolate has 128 MB, and a planet graph is tens of gigabytes. So the question is whether
a shortest-path query can be answered from **a few range reads** of a precomputed file, the
way a tile or a search shard is.

The lesson of `serving.md` §3.C applies: what decides the cost is **rounds**, not bytes.
Reads that can be listed before the query runs go out together. Reads that depend on what
the previous read said go out one after another, and each costs a trip to R2. Cloudflare
publishes no latency for a binding `get`. Third-party figures run from tens of milliseconds
to a 600 ms p50 in a competitor's benchmark (§6). So a design with forty sequential reads is
dead, and a design with three or four rounds is alive if R2 is near the low end.

## 2. What GraphHopper does

Read from the source of GraphHopper (https://github.com/graphhopper/graphhopper; paths under
`core/src/main/java/com/graphhopper/`, or from the root of its tree for `docs/`).

- **Graph.** Tower nodes (junctions and way ends) are vertices; the nodes between them are
  "pillars", kept only as the edge's geometry. A node record is 12 bytes (first edge,
  lat, lon); an edge is 29 bytes plus the bit-packed flags (both ends, a next-edge
  pointer per end, distance in mm, a key-value pointer, a 40-bit geometry pointer).
  Adjacency is an intrusive linked list per node. Nodes are sorted along a Hilbert curve
  after import (`GraphHopper.sortGraphAlongHilbertCurve`). The planet is about 415 M edges
  (`docs/core/deploy.md`, 2022).
- **Contraction hierarchies.** `PrepareContractionHierarchies` orders the nodes by a
  priority computed from the weights (`10 · edge difference + original edges`, with
  witness searches and lazy updates) and contracts them in that order. Shortcuts are
  20 bytes (28 turn-aware): both ends, weight, the two edges they skip. A node's upward
  shortcuts are contiguous. Base edge weights are recomputed at query time from the flags.
- **Query.** Bidirectional Dijkstra up the hierarchy with stall-on-demand; the turn-aware
  variant is A* without it. Shortcuts are unpacked recursively by `ShortcutUnpacker`, and
  geometry and path details are read per original edge.
- **Snapping.** `LocationIndexTree`, a quadtree over edge ids, then a `QueryGraph` that
  splits the snapped edge with a virtual node.
- **Profiles.** Weights are frozen when the hierarchy is built. A custom model per request
  is refused in CH mode (`Router`); it needs landmarks (LM/ALT), whose searches are far
  larger.
- **Cost.** The planet takes about 60 GB of RAM and 3 h to import, and 120 GB and 25 h to
  contract for a car with turn costs (5 h without) (`docs/core/deploy.md`).

**What does not travel.** Everything is a flat array addressed by id, and nothing is
partitioned. More importantly, the hierarchy's order comes from the weights. It is excellent
in memory, but which nodes a search reaches is known only as the search runs. A search
settles a few hundred nodes, so it reads a few hundred places. Porting GraphHopper's CH to
Rust and laying its arrays in a file would give a correct router that makes hundreds of
dependent reads per query.

## 3. Options

### A. Plain CH with a block layout

This is the closest prior art, and it is old: Sanders, Schultes and Vetter ran CH on a Nokia
N800 with 128 MiB of RAM and an SD card (Geisberger et al. 2012, §"mobile"). They numbered
nodes so that a search stays in few 4 KiB blocks. On Europe a cold query read **39 blocks**
in 56 ms, and a warm one 3.6 blocks; the file was 140 MiB (203 MiB with path lengths, 275 MiB
with pre-unpacked paths).

It is still adaptive: the 39 blocks are found one after another. That costs 56 ms on flash
and one to twenty seconds at 30 to 500 ms per R2 read. **Rejected**, but its two findings
carry over: a layout built for the query cuts reads about sevenfold, and the top of the
hierarchy is shared by every query, so it stays cached.

### B. Multi-level Dijkstra (CRP, OSRM's MLD)

The graph is partitioned in nested cells, and each cell gets a clique between its boundary
vertices. A query reads the original graph inside the cells of `s` and `t`, then the
cliques of their ancestors' siblings, up to the whole top level. **The set of cells is fixed
by `s` and `t`**, so it suits range reads. It handles turn costs well, and a new metric
costs seconds. But it scans 4 to 6 times more vertices than CH (2,766 to 12,683 on Europe),
and the top level is searched whole, so it has to sit in memory. It is a credible second
choice.

### C. Hub labels

Each vertex stores the hubs on its shortest paths. A distance is a merge of two labels:
**two reads**, microseconds of compute. On Western Europe a label averages 78 hubs and the
labels total 18.8 GB (HL-15). By estimate, the planet is 250 to 600 GB, a few dollars a
month on R2. But building them takes hundreds of gigabytes of RAM, and labels give a
distance, not a path. HLDB put labels on SSD: 3.3 ms per cold distance and 23.7 ms per cold
path, because the path walks parent pointers by random reads. **Rejected** for routing. It
would be the right tool for distance matrices, if that ever becomes the question.

### D. Customizable CH on a nested-dissection order

This is CH with a different order. Cut the graph recursively along small separators (Inertial
Flow, FlowCutter, KaHIP), number the vertices so that separators come after the two halves
they split, and contract in that order. The result is a CH whose **upward search space from
`v` is exactly `v`'s ancestors in the elimination tree**: the separators of the cells that
contain `v`, from its leaf to the root. It depends on `v` alone. So:

- **Every block a query needs is known before it runs.** Snap `s` and `t`, look up their
  leaf cells, and the reads are listed. They go out in one parallel round.
- **The top is shared.** The separators near the root hold the dense part of the search
  space (the CCH paper notes that "much query time is spent on the topmost clique"). Every
  query reads them, so they stay in isolate memory. A query pays only for its own branch.
- **The query is an elimination-tree walk**, not a Dijkstra with a heap. On Europe it covers
  about 650 vertices and 45k to 120k arcs per direction, in 0.16 to 0.5 ms (CCH paper; IFC
  gives 609 vertices and 102k arcs). That is comparable to CH, and the search space does
  not depend on the weights.
- **Metrics are a second pass.** Topology and order are built once. Weights are
  "customized" onto them in about a second for Europe on 16 threads. One graph can carry
  car, bike and foot, and later variants such as "avoid tolls", as extra weight columns.

**Chosen.** The rest of this document is D.

### E. Valhalla compiled to wasm

Valhalla already tiles its graph (3 levels: 4°, 1° and 0.25° tiles) and can read tiles over
HTTP. `tobilg/valhalla-wasm` (MIT, September 2026) runs it in Workers over R2, experimentally.
Its Liechtenstein benchmark grew wasm memory to about 166 MiB, past the isolate limit. Its
tiles average about 300 KB, its search is A* with heuristic level changes rather than an
exact hierarchy, and it is C++ we would not own. Worth reading, not building on.

### F. GraphHopper on a machine

This is the baseline the others must beat. For Switzerland it is a small VM and an afternoon.
For the planet it is 120 GB of RAM to build and tens of gigabytes to serve, on a server that
stays up. It is what `serving.md` §3.B is to tiles: the right fallback, and the wrong final
shape for this tree.

## 4. Is it a good idea?

Yes, with three conditions. If any of them fails, the answer becomes F.

1. **Not GraphHopper's CH.** A weight-driven order is right for memory and wrong for range
   reads (§3.A). The router must be a CCH on a nested-dissection order. That is still a
   contraction hierarchy, and its query is the same idea.
2. **Profiles are fixed at build time.** One request cannot bring its own custom model, which
   is also true of GraphHopper in CH mode. Per-request flexibility over range reads would
   need landmarks or plain Dijkstra, which read far too much.
3. **R2 must answer a range read in tens of milliseconds, not hundreds**, from the colos the
   readers are near, or the Cache API must absorb the difference. Nobody has published this
   number, and we can measure it in an afternoon with the Worker we already run. It is the
   first step of §8 and the gate for everything after it.

What makes it worth trying here: the archive, the positioned reader over R2 (`arpentry-io`,
`arpentry-worker/src/r2.rs`), the generation-in-URL discipline, the Cache API layer, the PBF
reader and the node store all exist. And a route over an immutable graph is as cacheable as
a tile.

## 5. Proposition

### The graph

Import from the PBF with `arpentry-osm` the way GraphHopper does. Junctions and way ends
become vertices; the nodes in between become the edge's geometry. Barriers split an edge.
Each profile (car, bike, foot) is a filter and a weight per edge in each direction. The
vertex set is the union over profiles; an edge a profile cannot use has an infinite weight
in that profile's column. One topology, one order and one archive serve every profile.

**Turns.** Car needs turn restrictions, or it routes through illegal left turns. The exact
answer is a turn-expanded graph (vertices are directed edges), which is 2 to 3 times larger
and slower to build (edge-based CH on Europe: 3.14 GiB against 0.60 GiB, survey Table 2).
Foot and bike do not need it. The first build is node-based for every profile. Turn
restrictions come second, either as the turn-expanded graph or as node splitting at the
junctions that carry a restriction, whichever measures cheaper (§9).

### The order

Recursive bisection by Inertial Flow: project the vertices on a few lines, run max-flow
between the two extremes, and keep the smallest cut. This is simple, parallel, and within a
few percent of FlowCutter and KaHIP on road graphs (IFC paper). It is computed once per
build, on the build machine. Continents and islands separate for free, so the planet's top
separators are small. The result is a **separator tree**. Its leaves are cells of a few
thousand vertices, and vertex ids are assigned so that every tree node's separator is one
contiguous range of ids. With those ids, a vertex's tree node is a binary search in a small
in-memory table.

### The archive

One file per generation, with a header and a directory like PMTiles. It has four parts:

```text
directory   per tree node: id range, offset and length of its block      in memory, ~MB
top         blocks of the tree nodes above depth D                       in memory once read
chains      per leaf cell, one blob: the cell, and copies of the         one read per endpoint
            separators of its ancestors below D
detail      per leaf cell: original edges' geometry, names, road class   read along the route
```

A block holds, for each of its vertices, its upward arcs (target and one weight per profile
per direction) and its elimination-tree parent.

**Chains duplicate on purpose.** A separator just below the top is copied into every chain
under it. The duplication is the price of answering "everything below the top for this
endpoint" in **one** read, which is the lesson of `serving.md` §3.C: what a request needs
should be one addressed blob. Storage on R2 costs $0.015 per GB-month, so a tenfold
duplication of a 10 GB graph is $1.50 a month. `D` is the knob: a larger top means less
duplication and more memory. Pick it so that the top fits in about 48 MB of the isolate,
and measure the duplication that results.

### A query

1. **Snap** `s` and `t`: one read each, in parallel, from a snap index (below). Each
   answers the edge, the position along it, and the edge's two vertex ids.
2. **Chains**: one read per endpoint, in parallel, plus any top block not yet in memory.
   The leaf cells come from the vertex ids.
3. **Search**: an elimination-tree walk up from both ends of `s`'s edge (seeded with the
   partial weights to each end), and the same down to `t`. Then take the best meeting
   vertex. No virtual nodes and no query graph: a snapped point is two seeded starts.
4. **Unpack and draw**: shortcuts expand through their middle vertex, which is always lower
   in the tree. A middle vertex below the top lies in some leaf cell along the route, so
   unpacking reads the chains of the cells the route crosses. It also reads their detail
   blocks for the geometry, which a route needs anyway. These reads are discovered while
   unpacking from the top down, in at most a few parallel rounds. If measurement says too
   many rounds, store with each arc above a threshold the leaf cells it crosses (Sanders et
   al. paid +35% for fully pre-unpacked paths). Then this step is one round too. Measured,
   the rounds came from somewhere else, and *regions* answer them (§10).

**Cold, this is 3 to 4 rounds. Warm, the top and recent chains are in memory or in the
Cache API.** At 30 ms a round, a cold route costs about 120 ms plus compute. At 500 ms a
round it costs two seconds, which is why §4.3 is a gate.

### Snapping

A PMTiles archive at zoom 14, built with `arpentry-pmtiles`. Each tile holds the routable
edges that cross it: geometry at full precision, edge id, both vertex ids, and which
profiles may use it. One read per endpoint, plus directory reads that stay cached. A
reader who clicks the map lands in a tile they have likely already loaded for display, but
the display tiles carry no graph ids, so this is a separate archive.

### Sizes, by estimate

| Part | Switzerland | Planet |
| --- | --- | --- |
| Vertices (junctions) | about 2 M | 150 to 300 M |
| CCH arcs, every profile | tens of MB | 5 to 15 GB |
| Chains with duplication | to measure | to measure (×3 to ×10) |
| Detail (geometry, names) | about 100 MB | 30 to 80 GB |
| Snap index | about 100 MB | 30 to 80 GB |

These are anchored on GraphHopper's 415 M planet edges and the CCH papers' arcs per vertex.
Germany measured the chains' duplication (§12): not a constant factor, as estimated here,
but one that grows with the graph.
Switzerland fits in one isolate whole. The format is still the planet's from the start, as
search did: the Swiss build changes the data and not the code.

## 6. Limits to design within

From Cloudflare's documentation as of October 2026 (sources below).

- **Memory.** 128 MB per isolate, wasm included: the top, the chain cache and the query's
  arrays. A query touches about 1 MB of arcs per direction on a continent.
- **CPU.** 30 s by default on the paid plan. A query is milliseconds of compute.
- **Six simultaneous connections per request**, R2 and Cache API calls included. A seventh
  waits. This, not the subrequest count, caps the width of a round. Snap and chains are
  2 to 4 reads, so they fit; unpacking a long route may not, which is another reason for the
  per-arc cell lists of §5.
- **Subrequests.** 10,000 per request on the paid plan since 2026-02-11. Not a constraint.
- **R2.** $0.36 per million range reads and no egress. A cold route of about 10 reads costs
  $0.0000036. Latency: unpublished, see §4.3.
- **Caches.** The Cache API is per colo. Workers Cache (July 2026) is tiered and collapses
  requests, which may suit chain blocks better. Workers KV is an option for the top if
  loading it from R2 on every cold isolate measures too slow.

## 7. Interfaces

Sketches that fix the shape; names may move.

```rust
/// A routing archive opened over a positioned reader: the directory read, the top cached.
pub struct Router<R: AsyncReadAt> { /* reader, directory, top, chain cache */ }

impl<R: AsyncReadAt> Router<R> {
    pub async fn open(source: R) -> Result<Self, RouterError>;
    /// The best route between two points for a profile, or `None` when the points are not
    /// connected for it -- a value, not an error.
    pub async fn route(&self, from: LonLat, to: LonLat, profile: Profile)
        -> Result<Option<Route>, RouterError>;
}

/// What the build writes: the graph, its order, its metrics, the archive.
pub fn build(graph: &Graph, profiles: &[ProfileSpec], out: &mut impl Write) -> io::Result<()>;
```

Crates: `arpentry-routing` for the graph, the order, the CCH, the archive and the query,
building for `wasm32` without its build-side features as `arpentry-pipeline` does. Commands
in `arpentry-cli`: `route build <pbf> <archive>` and `route query <archive> <from> <to>`.
In the Worker: a third `SERVICE`, `routes`, at `routes.arpentry.com`, with the generation in
the path as for tiles and places.

Built, the shapes differ. An archive is one profile's, so `Router::route` takes no profile,
and it takes the stops between the two ends. `archive::write` writes an archive from a
customized hierarchy. `route build <source> <directory>` writes a `<profile>.routing` for
each of `--profiles`.

## 8. Order of work

Each step is useful alone, and each one gates the next.

1. **Measure R2 from the Worker.** In the existing `arpentry-worker`, time ranged gets of
   64 KB to 1 MB: cold and warm, same region and another continent, R2 against a Cache API
   hit, and six in parallel against one. A day's work. **Stop here** if a warm read from a
   distant colo is in the hundreds of milliseconds and the Cache API does not save it.
2. **Graph and Dijkstra, in memory, natively.** Done 2026-10-07, without the comparison
   with GraphHopper. Import Switzerland into vertices, edges,
   geometry and three profiles. Plain bidirectional Dijkstra is the reference every later
   step is checked against. Compare a few hundred routes with GraphHopper on the same
   extract (distance within rounding, same roads).
3. **Order and CCH, in memory.** Done 2026-10-07. Inertial Flow bisection, the contraction graph,
   customization, the elimination-tree query, unpacking. Check that it gives the same
   distance as Dijkstra on 10,000 random pairs. Measure search spaces, tree height and
   separator sizes per depth.
4. **The archive.** Done 2026-10-07, over a file; not yet over `Http`. Top, chains, detail and the snap index, written by `route build` and
   read by `route query` over a file and over `Http`. Count reads and rounds per query, the
   duplication against `D`, and the bytes per cold route.
5. **The Worker.** Written and deployed 2026-10-07 as `apps/routes`; what it measured is in
   §10, *Waves*, and §12, *Served*. `routes.arpentry.com` over the Swiss archive. Measure cold start, memory,
   p50 and p95 per route from several colos, and cost per thousand routes.
6. **Turn restrictions**, for car (§9).
7. **A larger extract** (Europe), on a build machine. Measure build time and memory, archive
   size and duplication. This is where the planet's numbers stop being estimates. Germany,
   built 2026-11-16 (§12), showed the chains' copies growing as the square of the graph. The
   planet was built on 2026-11-18, once version 6 stored every record once, and without
   Europe before it (§12, *The planet, built*).

## 9. Open questions

- **Turns.** A turn-expanded graph or node splitting at restricted junctions. Decide in step
  6, by size and build time on Switzerland, checked against GraphHopper's turn-aware routes.
- **`D`, and where the top lives.** Isolate memory loaded from R2, KV, or the Worker bundle.
  Decide in step 4 from the measured size of the top levels. Decided: read from R2 when an
  isolate opens the archive, and cut to a size in memory (§10, *Version 4*).
- **Unpacking rounds.** Discovered as the route unpacks, or listed per arc. Decide in step 4
  by counting rounds on long Swiss routes. Switzerland is small, so also check one route
  from Geneva to St. Gallen, and in step 7 one across Europe. Decided: discovered as the route
  unpacks, from blocks that hold only what paths take (§12, *Through blocks*).
- **Instructions.** Turn-by-turn text needs names, road classes and angles per edge, which
  the detail blocks carry. The format of the response (GeoJSON, a polyline and steps) is
  still open. The response is a GeoJSON feature since; the archive holds no names, and there
  are no instructions.
- **Our own CCH or a crate.** `rust_road_router` (KIT, BSD-3) is the research reference;
  the `cch` crate (MIT, 0.3) is young. The CCH itself is small (contraction graph,
  triangle customization, tree query), so it is likely better written here against the
  archive layout, with the reference as the oracle. Decided: written here, and checked
  against Dijkstra.

## 10. Proof of concept

Built 2026-10-07 and measured on `switzerland-latest.osm.pbf` (547 MB) on a 10-core laptop,
release build. `crates/arpentry-routing` holds the library. The commands are
`arpentry route build`, `query`, `bench` and `serve`. The last serves a page where two
clicks draw a route over `tiles.arpentry.com`. `tours` and `circuit` came later
(`docs/tours.md`, `docs/circuits.md`).

### The build

| Stage | Time | Result |
| --- | --- | --- |
| Import | 4.5 s | 2,793,678 junctions, 3,503,037 edges, the three profiles together |
| Order (Inertial Flow, Dinic) | 13 to 16 s | 371,657 cells, 39 levels |
| Contraction | 0.4 s | 12,991,955 arcs (3.7 per edge) |
| Customization, per profile | 0.4 to 0.8 s | one thread |
| Archive, per profile | 2 to 6 s | car 249 MiB, bike 471 MiB, foot 565 MiB |

- **Search space.** The elimination tree is 499 deep on average and 1,009 at most. That is
  the order of the 654 the CCH paper reports for Europe with KaHIP. A cheap order on a small
  country gives a search space of a continent's size, which is acceptable here.
- **Correctness.** The build's `--check` compared 200 routes of the hierarchy and 200 of the
  archive per profile with Dijkstra on the graph, the archive's seeds included. That is
  1,200 routes, and none disagreed.
- **The whole build** of the three profiles, checks included, takes under three minutes and
  a few GB of memory. GraphHopper takes 25 h and 120 GB to contract a car planet with turn
  costs. The comparison is not like for like (no turns here, and a country instead of the
  planet), but customization is linear and the order is the only stage that grows faster.

### Rounds, reads and bytes

`arpentry route bench` answers routes between random points in the snap tiles. "Cold"
empties every cache before each route; "warm" keeps what the earlier routes of the run read.
Car, 300 routes per row, on archives of version 3, whose top was every cell of at least so
many vertices (*Version 4* below has the top by its size in memory):

| Leaf / top threshold | Archive | Top | Cold rounds (mean, max) | Cold reads | Cold read | Here, cold |
| --- | --- | --- | --- | --- | --- | --- |
| 4,096 / 262,144, before regions | 258 MiB | 0.6 MiB | 7.4, 10 | 45 | 6.3 MB | 49 ms |
| 4,096 / 262,144 | 277 MiB | 0.6 MiB | 4.5, 5 | 40 | 6.0 MB | 49 ms |
| 1,024 / 262,144 | 494 MiB | 0.6 MiB | 4.5, 5 | 59 | 5.6 MB | 50 ms |
| 16,384 / 262,144 | 214 MiB | 0.6 MiB | 4.5, 5 | 28 | 9.5 MB | 71 ms |
| **2,048 / 65,536** (the default) | 249 MiB | 1.2 MiB | 4.5, 5 | 52 | 3.4 MB | 28 ms |
| 4,096 / everything above the leaves | 191 MiB | 3.7 MiB | 3.6, 4 | 37 | 3.4 MB | 27 ms |

The routes average 175 km, up to 490. Within 20 km, the default layout answers cold in 4.1
rounds, 14 reads and 0.6 MB, and in 5 ms here. Warm, a route takes about 3 rounds and a few
hundred KB.

Single routes, cold, with the default layout:
- Lausanne to Zürich by car: 224 km, 2 h 19, 4 rounds, 72 reads, 5.9 MiB, 55 ms;
- Lausanne to Geneva by bike: 60 km, 4 rounds, 2.8 MiB;
- across Bern on foot: 0.9 km, 3 rounds, 1 MiB, 8 ms.

"Here" is a local file, where a read costs microseconds, so it measures decoding and
compute. A route from a bucket costs about `rounds × round trip + here`. At 30 ms per round
trip, a cold long route is 165 ms on the default layout and 135 ms with everything in the
top. Deployed, the estimate proved to count the wrong thing; see *Waves* below.

### What the measurements changed

- **The search was never the problem; unpacking was.** The search takes one round, as
  predicted: a chain per endpoint holds everything it climbs. Unpacking took five more. A
  middle vertex was read through the chain of the first leaf below it, and a chain holds one
  branch, so every level of middle separators the path went down through cost a round.
  *Regions* fix it. Each middle separator is stored once more, grouped by the subtree of a
  middle cell whose parent is in the top. Unpacking then reads the regions its path crosses
  in one round and the leaf chains in a second, however deep the middle of the tree is. Cold
  rounds fell from 7.4 to 4.5, and the maximum from 10 to 5. The cost is 3 to 10 MiB of
  regions per profile.
- **A cold route is 4 or 5 rounds:** snap, chains, regions, leaves, plus a second snap round
  when nothing lies within 100 m of the point (random points in the Alps; rarely a click).
  Snap tiles hold every edge within 100 m of their border, so one tile answers almost any
  point near a road.
- **Bytes are the corridor's.** A long route reads the chain of every leaf it crosses, with
  the geometry and arcs of the whole leaf. That is 3 to 6 MB for 175 km. Smaller leaves read
  fewer bytes but copy more separators into chains: 1.35 records per vertex at 1,024,
  against 1.09 at 2,048.
- **For a country, put everything above the leaves in the top.** Switzerland's separators
  above the leaves are 3.7 MiB, read once when an isolate opens the archive. A cold route
  is then 3 or 4 rounds and 3.4 MB. Regions are for when the top no longer fits: Europe and
  the planet.
- **One archive per profile**, not one for all as §5 proposed. The order and the topology
  are shared at build time, but each archive carries its own copy of them. That way a
  route reads only its own profile's weights, and storage is cheap. Merging them remains
  possible: a block per profile per cell.
- **The reader builds for `wasm32-unknown-unknown`** without the build feature, into a
  Worker of 1.8 MB of wasm.
- **An isolate cannot keep a country's blocks.** A cold long route decodes some 16 MiB of
  blocks (5.9 MiB read, Lausanne to Zürich), so a router kept the freshest 16 MiB of blocks
  and 4 MiB of snap tiles, and a Worker holds one per profile in its 128 MB. That proved too
  much; see *Memory*. Within that
  budget, routes between random points barely share blocks: warm, a route reads 48 blocks
  where cold it reads 52, against 10 when nothing was dropped. The warm rows above are
  without a budget. What an isolate keeps serves a reader asking around one place; what
  carries the rest is the edge's cache of whole routes, and, if measurement says so, a
  Cache API layer under blocks.

### Waves

Deployed on 2026-10-07, cold car routes from the Worker took 0.4 s across Lausanne and 1.2
to 1.6 s between cities, all in 3 or 4 rounds. The time follows the reads, not the rounds. A
Worker has six connections open at once (§6), so a round of 40 reads goes out in seven
*waves*, one after the other. Counted that way, Geneva to Bern is 9 waves for 1.2 s and Basel
to Lugano 12 for 1.5 s: about 130 ms a wave. `Reads` now counts waves, and `route bench`
estimates a route's time from them.

Most of a long route's reads are leaf chains, and chains are written in the order of their
leaves, so the cells along a route lie near each other in the archive. A round now reads
spans that touch as one, and then joins the narrowest gaps up to 256 KiB until the round fits
the fewest waves it can. A join is worth its bytes only where it saves a wave, so a round of
six reads or fewer is left as it is. Car, 300 random routes, cold:

| Joining | Waves (mean, p95) | Reads | Read |
| --- | --- | --- | --- |
| nothing, before | 11.1, 19 | 52 | 3.5 MB |
| spans that touch | 9.0, 15 | 40 | 3.5 MB |
| **gaps to 256 KiB** (the default) | 6.6, 10 | 29 | 4.5 MB |
| gaps to 1 MiB | 5.3, 7 | 22 | 7.3 MB |
| gaps to 4 MiB | 4.8, 6 | 18 | 11.1 MB |

Within 20 km nothing changes: 4.1 waves, and as many bytes. Lausanne to Zürich falls from
14 waves to 8, Basel to Lugano from 12 to 6, Geneva to Bern from 9 to 6; at 130 ms a wave
that is 0.4 to 0.8 s less a route. The floor is the rounds, 4 or 5. A wider gap reaches it
only by reading two to three times the bytes, and whether that pays depends on how R2's
time grows with a read's length, which the Worker should measure before the gap moves.

What remains past the floor is the width of the leaf round. Drawing the middle of a long
route without reading its leaves -- the paths of the top's arcs stored with their geometry,
a "highway level" -- would leave a long route about as many reads as a short one. What that
costs in bytes is the first thing to count, at build time, before building it.

### Memory

Deployed, one long route in ten failed with "the Worker's code had hung", three profiles
asked at once more often than one. It was memory. wasm memory only grows, and an isolate
has 128 MB for it and everything else; where an allocation cannot grow it, Rust aborts in
the middle of a callback, the route never answers, and the runtime, seeing nothing pending,
calls it hung. A preview reporting its memory climbed past 115 MiB over a few long routes
before one failed.

A long route decodes 30 to 50 MiB of blocks while it runs, nearly all of it records rather
than shapes: Lausanne to St. Gallen by car decodes 41 MiB of records and 3 MiB of shapes
from 9 MiB read. A third is the same separators, copied into every chain the route crosses;
the rest is the leaves' and regions' records, whole, for the few vertices a route touches in
each. With every router keeping 16 MiB of blocks and 4 MiB of tiles, and the page asking
car, bike and foot at once, three long routes did not fit.

So a router now keeps 2 MiB of blocks and 1 MiB of tiles, reads at most six at a time, and
the page asks the chosen profile first and the others one after the other. Three at once,
failures fell from 12 in 60 long routes to 4 with the smaller budgets alone; one at a time,
none of 24 failed, at 91 MiB at most.

Then the working set itself. A route held every block it read until it drew the line, though
an arc unpacks only through the record of its lower end, and a middle vertex lies below both
ends: what a block holds is needed only while the arcs that descend into it are unpacked.
So a route now keeps the top and the chains of its ends, and passes the rest through one at
a time. Each round's reads are handed over as they arrive, last in the archive first --
regions before the leaves they unpack into -- held compressed until their turn; each block
is decoded, every arc it can unpack is unpacked, every edge found is copied out with its
shape, and the block goes. A block an arc needs after it went is a hit in the router's
2 MiB, or a read in the next round; on 300 random car routes there was neither more rounds
nor more reads than before.

Measured with a counting allocator: a long route (Lausanne to St. Gallen) adds 8 to 9 MiB
at its peak over the opened archive, against 55 to 64 before; a short one, 4 to 5. The
routes are byte for byte the same on 48 pairs, and 1,200 agree with Dijkstra. What an
opened archive holds is now the larger part: 10.8 MiB a profile, nearly all the decoded top
(the directory is 15,914 units, under 1 MiB), and opening peaks at 28 to 30 MiB while the
read, inflated and decoded copies of the top coexist.

### Version 4

Two changes to the archive, both for the planet, where a top of every cell above a vertex
count would not fit an isolate at all.

**A profile's archive leaves out the arcs it cannot take either way.** The graph is shared
by the profiles, so a car's hierarchy holds every footpath's arcs, closed to it. Such an arc
is on none of the car's routes: a search gains nothing through it, and no path unpacks into
it. In Switzerland's top they were 69% of the car's arcs, 29% of the bike's and 14% of the
walker's. The car's archive fell from 272 to 190 MiB, the bike's from 516 to 442, the
walker's from 662 to 625.

**The top is chosen by its size in memory.** `route build --top` is now the MiB the top may
take once read (8 by default): the largest cells' separators go in first, each after its
parent's, while they fit. The budget names what an isolate can afford, and the build finds
the levels; with the closed arcs gone, 8 MiB holds more levels than a vertex count did, and
the car's chains copy almost no separators (1.01 records per vertex).

**A block is read in place.** It is stored as its length, then its words deflated; the
reader inflates it straight into a buffer of words, checks that its columns fit, and views
them where they lie. Nothing is copied out, and a line is decoded only when it is drawn.
This changed the format to version 4: the Worker's `ROUTING_KEY` then named the version
(`switzerland-4`), so that new archives were uploaded under new keys before the reader that
reads them was deployed.

Measured on the Swiss archives with elevation, with a counting allocator, per profile:

| | Version 3 | Version 4 |
| --- | --- | --- |
| Held once opened | 10.8 MiB | 8.8 MiB |
| Peak while opening | 28 to 30 MiB | 12 MiB |
| A long route adds (Lausanne to St. Gallen) | 8 to 9 MiB | 3 to 6 MiB |
| Car, 300 cold routes: reads, bytes, time here | 29.1, 4.5 MB, 32 ms | 26.8, 2.8 MB, 15 ms |

1,800 routes of the three archives agree with Dijkstra. The page now asks only the chosen
profile for a route, and another when it is chosen, and `/routes.json` finds the archives
without opening them, so an isolate opens a profile only when a route is asked of it.

### Not done yet

- **R2 latency (step 1)**, and with it the Worker's numbers (step 5), beyond a first look.
  `apps/routes` deploys `arpentry-worker` with `SERVICE = "routes"`, and the `Router` runs over
  its `R2` reader unchanged. A handful of routes from one place gave about 130 ms a wave
  (*Waves*). How a wave's time grows with the length of its reads, and p50 and p95 from
  several colos, are still to measure.
- **The comparison with GraphHopper's routes.** Speeds are a small subset of its models, so
  the comparison is of roads taken, not times.
- **Turn restrictions, barriers and ferries**, and names and instructions in the response.
- **A Europe build**, where the order's time and memory and the regions' sizes would stop
  being extrapolations. Germany came first (§12), and changed what Europe waited on; the
  planet was then built without it.
- **Fewer bytes per route.** Chains hold the geometry and arcs of the whole leaf. Splitting
  a leaf's records from its geometry would read the geometry only along the route. Reading
  regions instead of copies would let chains drop their copies of the separators. Version 6
  does away with both (§12).

### Version 5

Added 2026-10-09, for circuits (`docs/circuits.md`). A snap tile's edges carry their class
of road -- eight groups of `highway`, `Class` in `profile.rs` -- and their number in the
graph, so that `Router::area` reads every road of a rectangle once from the tiles that meet
it. The archives grow by 2.5 to 3.9%: car 199 to 207 MB, bike 464 to 476, foot 655 to 672.
The Worker's `ROUTING_KEY` became `switzerland-5`.

### Tours

Added 2026-10-08: `Router::matrix` answers the times between many points from one climb per
point, joined pairwise at the ancestors they share, in three rounds of reads whatever their
number. `docs/tours.md` has it, and the solver of vehicle routing it feeds.

## 11. Elevation

Added 2026-10-07. Mapterhorn's `planet.pmtiles` holds Terrarium tiles to zoom 12, about
13 m a pixel at Swiss latitudes. The Swiss extract is 2,618 WebP tiles and 314 MB, taken
over HTTP with `pmtiles extract --bbox=5.9,45.8,10.5,47.9 --maxzoom=12` into
`data/mapterhorn-switzerland.pmtiles`. `route build --elevation <archive>` lays the graph
on it.

**Reading the ground.** `arpentry-dem` gained `terrain`: `decode` turns a terrain tile's
image into a grid, and `Terrain` hands out an archive's deepest tiles, each answering the
elevation of a point by bilinear interpolation. `arpentry-relief` now decodes through the
same function instead of its own copy. The import samples every edge at most every 20 m,
groups the samples by tile, and decodes each tile once, in parallel. That adds 45 s to the
Swiss import.

**Cleaning it.**
- **Bridges and tunnels** (`bridge` or `tunnel` other than `no`) are drawn straight from
  end to end. Their ground is a valley floor or a mountain, not the road.
- **Everything else** is averaged over 100 m either side along the road, with the ends
  kept so that edges meet at one height.
- **Ascent is still overstated on long routes.** Lausanne to Zürich by car counts 1,869 m
  up. Counting only changes of 10 m or more gives 1,352 m. Widening the smoothing from
  ±50 m to ±100 m barely moved it, so the excess is not pixel noise alone. Checking a
  profile against a surveyed road is the next step before the figure is shown to anyone.

**Weighing it.** A profile's speed on a way is its speed on the flat. Each 20 m stretch is
then timed at its own gradient, so an edge has different weights in its two directions.
- **Walkers** follow Tobler's hiking function: fastest on a slight descent, slower both up
  and steeply down.
- **Cyclists** hold a constant 150 W (90 kg, upright). They slow uphill and speed up
  downhill, between 3 and 40 km/h.
- **Cars** keep their speed.

The hierarchy took the asymmetric weights without change. The archives agree with Dijkstra
on 1,200 checked routes again.

| Route | Flat | With elevation |
| --- | --- | --- |
| Bike, Brig → Simplon Pass | 19.6 km, 1 h 08 | 20.5 km, 3 h 02, 1,369 m up |
| Bike, Simplon Pass → Brig | 19.6 km, 1 h 08 | 19.6 km, 45 min |
| Bike, Ouchy → Lausanne cathedral | 3.3 km, 12 min | 3.2 km, 27 min, 186 m up |
| Bike, Lausanne cathedral → Ouchy | 3.3 km, 12 min | 3.2 km, 10 min |
| Foot, Zermatt → Riffelberg | 6.5 km, 1 h 19 | 7.6 km, 3 h 03, 1,031 m up |
| Foot, Riffelberg → Zermatt | 6.5 km, 1 h 19 | 7.3 km, 2 h 18 |

The Zermatt walk should land near the times on the yellow signposts (about 3 h up, 2 h
down); the signposts were not checked. Climbing made a first fault of the bike profile
plain: it allowed every `path`, and the cheapest way up the Simplon was a mountain trail
over a 2,369 m ridge. Bikes now keep off trails graded harder than `sac_scale=hiking` or
`mtb:scale` 1, as `GraphHopper`'s do. Walkers keep off alpine grades.

**Carrying it.** Every shape point stores its height in decimetres, in the blocks and the
snap tiles. A route returns a height per point and its total ascent and descent. GeoJSON
coordinates have a third value, and the map page draws a profile. Rounds are unchanged.
The archives grow by 10 to 20% (bike: 516 MiB against 471), and a cold bike route reads
23% more bytes (6.9 MB against 5.6 MB).

## 12. Germany, and the planet

Step 7 of §8, on a country rather than Europe. Measured on 2026-11-16 on the server the
planet's map was built on (`docs/planet.md`: 64 cores, 503 GB of memory), from Geofabrik's
`germany-latest.osm.pbf` of 15 November (4.9 GB), laid on Mapterhorn's planet archive, the
three profiles in one `route build`, with `--check 50`. It was to say whether the planet's
archives can be built on that machine. As the archive stands, they cannot: not for want of
memory or time, but because the archive grows as the square of the graph.

### The build

| | Germany | Switzerland (§10) |
| --- | --- | --- |
| Import | 386 s: 21,592,087 junctions, 27,718,550 edges | 50 s with the ground: 2.79 M, 3.50 M |
| Order and contraction | 380 s: 2,858,967 cells, 49 levels | 13 to 16 s: 39 levels |
| Arcs | 110,051,881, 4.0 per edge | 12,991,955, 3.7 per edge |
| Elimination tree | 1,371 deep on average, 2,187 at most | 499 and 1,009 |
| Customization, per profile | 5 to 9 s | under a second |
| Writing | car 27 s, bike 69 s, foot 76 s | 2 to 6 s |

The run took 25 minutes, 9 of them comparing 300 routes with Dijkstra, none of which
disagreed; 3.8 core-hours, 9 cores on average. Its peak resident memory, 51 GB, came while the
walker's archive was written: `write` encodes every chain, region and tile of an archive
before it writes the first. The import peaked at 26 GB in its first 40 seconds, its parallel
part, which reads the file twice and samples the ground under every edge at once. It then
ran five minutes on one core at 18 GB. Nothing was profiled, but the likeliest cause is
`Graph::new`, which times every 20 m stretch of every edge, for each profile and direction,
one after the other, a bike's speed being a bisection of 60 steps made twice per stretch.

### The archives

| | Switzerland | Germany | Growth |
| --- | --- | --- | --- |
| Junctions | 2.79 M | 21.6 M | ×7.7 |
| car | 207 MB | 10.7 GB | ×52 |
| bike | 476 MB | 38.0 GB | ×80 |
| foot | 672 MB | 44.3 GB | ×66 |

Per junction, the car's archive went from 74 bytes to 497, the bike's from 170 to 1,760 and
the walker's from 241 to 2,053: the bytes per junction grew about as much as the graph. The
chains are 92% of the car's archive and 96% of the others: 108,027 chains of 9.4, 34.6 and
40.4 GiB, holding 1.57, 1.79 and 1.81 records per junction where Switzerland's car held 1.01.
The regions hold each middle separator once, and are 40, 106 and 121 MiB: the chains, which
hold the same separators copied and the leaves, are 230 to 330 times as large.

This is the duplication §5 accepted on purpose, past the scale it was priced at. A chain
copies every middle separator above its leaf. The top's 8 MiB held nearly every level above
the leaves of Switzerland's car; it holds only the highest few of Germany's, and every
level below is copied into each leaf beneath it. The records copied are the separators',
which carry the most arcs, and the shapes of the edges those arcs stand for. A separator
grows with its cell, and the leaves it is copied into grow with the cell too, so the copies
grow as the square of the graph. A leaf of 16,384 rather than 2,048 would divide them by
about eight, and leave them growing as fast.

### Routes

`route bench`, 300 random routes per row, cold; warm reads the same, as random routes share
no blocks. Germany's routes are 425 km on average, Switzerland's 175 km:

| | Rounds | Waves | Reads | Read, mean | Read, at most |
| --- | --- | --- | --- | --- | --- |
| Switzerland, car (§10) | 4.5 | 6.6 | 26.8 | 2.8 MB | |
| Germany, car | 4.6 | 11.8 | 58.5 | 36.5 MB | 92.6 MB |
| Germany, bike | 4.1 | 13.4 | 67.8 | 174 MB | 583 MB |
| Germany, car within 20 km | 3.9 | 3.9 | 9.2 | 3.6 MB | 16.7 MB |

The rounds held: the layout still lists its reads before it makes them. The bytes did not. A
route reads the chain of every leaf it crosses, and each chain now carries the copies: a
German car route reads thirteen times a Swiss one's bytes for under three times the
distance, and a short one six times (0.6 MB in Switzerland). A bike route reads 174 MB on
average and 583 MB at most, from a bucket, for one answer. None of this was tried in the
Worker.

### The planet

The planet holds 269.7 million `highway` ways, against Germany's 16.4 million and
Switzerland's 2.05 million (taginfo, 15 November 2026). Germany's graph is 7.9 times
Switzerland's, as its ways are 8.0 times as many, so the planet's graph would be about 16
times Germany's: some 355 million junctions, 455 million edges and, at 4.2 per edge, 2 billion
arcs.

- **The archives do not fit.** Growing as the square of the graph, they would be some 270
  times Germany's 93 GB: about 25 TB, against the 7 TB of the server's empty disk. Were the
  bytes per junction to stop growing at Germany's, they would still be 1.5 TB, the bike's
  620 GB alone, and `write` holds an archive whole in memory.
- **Nor could they be served.** A long route reads every chain it crosses, and the planet's
  chains would carry copies of separators larger again: hundreds of megabytes a route.
- **The import is at the edge.** Sixteen times Germany's 26 GB is 430 GB of 503, and the
  ground is sampled by the length of road, which outside Europe grows faster than the count
  of ways.
- **Time is not the obstacle.** Scaled from Germany, the import takes under two hours, the
  customization minutes and the writing tens of minutes per profile. The order grows faster
  than the graph: hours, not days.

So the planet was not built then, and the routes Worker went on reading `switzerland-5`.

### What would have to change

In order, each measured on Germany before the next. The first is done, in another shape:
*Version 6* below.

1. **Copy a separator a bounded number of times.** What a search climbs is known from its two
   leaves before it starts, so it stays one round wherever the separators are stored; where
   they are stored decides how many reads that round makes. Stored once, as in the regions,
   it is one read per middle level, some forty. Bands bound both: cut the middle levels into
   bands of `k`, and give each cell at a band's foot one block with the separators of its
   ancestors up to the band's top. A separator is then copied at most `2^(k-1)` times rather
   than into every leaf below it, the bands take about `2^k / k` times the regions, and a
   search reads a leaf and one block per band. With `k` = 6: some seven reads per endpoint,
   and for Germany about ten times the regions, 0.4 to 1.2 GB per profile beside the
   leaves, where the chains are now 9 to 40 GiB.
2. **Unpack long routes without their leaves.** A route reads every leaf it crosses for the
   arcs and shapes it unpacks into. Without the copies a leaf is a few tens of KiB, but a
   route across a continent crosses thousands. The arcs of the upper levels can carry the
   path they stand for, simplified, so that the middle of a long route is drawn from the
   blocks its search read already: the "highway level" of *Waves*. Sanders et al. paid 35%
   more for paths unpacked in advance.
3. **Write as it encodes.** Encode a batch of blocks in parallel and append it, so that `write`
   holds a batch, not the archive.
4. **Lay the ground in batches.** Sample, look up and smooth the edges a batch at a time,
   sorted by tile, so the import holds the samples of a batch; and time the stretches in
   parallel in `Graph::new`, which runs on one core.
5. **Number shape points in 64 bits.** `Graph` numbers them in `u32`. At 11 to 13 nodes a
   way, an estimate, the planet's routable ways hold 3 to 3.5 billion shape points, against
   the 4.3 billion a `u32` counts; past them, the build stops at the end of the import.

Then Europe, as step 7 of §8 first asked, before the planet.

### Version 6

Built the same day: the first change, in another shape than the bands above. Bands serve the
search alone, and unpacking would still have needed the regions, which hang below a top of
fixed size and so grow with the graph too. Instead every record is stored once, and the
separators between the leaves and the top are cut into *pieces*: connected parts of the
separator tree, every branch of them, of about `route build --piece` KiB in memory (1,024 by
default). They are filled from the leaves up, so the many small separators near the leaves
share full pieces. The directory names, for each block, the one that holds the separator next
above, so a search still lists every read before it makes one: the leaf of each end and the
pieces above it. Chains and regions are gone, and the Worker's `ROUTING_KEY` became
`switzerland-6`.

| | Version 5 | Version 6 | Per junction |
| --- | --- | --- | --- |
| Switzerland, car | 207 MB | 206 MB | 73 bytes |
| Switzerland, bike | 476 MB | 415 MB | 148 |
| Switzerland, foot | 672 MB | 546 MB | 195 |
| Germany, car | 10.7 GB | 1.57 GB | 73 |
| Germany, bike | 38.0 GB | 3.15 GB | 146 |
| Germany, foot | 44.3 GB | 3.68 GB | 170 |

The archive now grows as the graph does. Germany's build peaked at 26 GB rather than 51, the
import's peak, and wrote each archive in 14 to 22 s. Half of an archive is its snap tiles:
766 MiB of the car's 1,497, beside 686 MiB of leaves and 40 MiB of pieces. 300 routes of
Switzerland's archives and 300 of Germany's agree with Dijkstra.

Routes, 300 random ones per row, cold, as in *Routes* above:

| | Rounds | Waves | Reads | Read, mean | Read, at most |
| --- | --- | --- | --- | --- | --- |
| Switzerland, car | 4.5 | 6.2 | 28.2 | 2.9 MB | 8.4 MB |
| Germany, car, version 5 | 4.6 | 11.8 | 58.5 | 36.5 MB | 92.6 MB |
| Germany, car | 6.3 | 9.5 | 48.8 | 8.7 MB | 20.1 MB |
| Germany, bike | 6.8 | 12.0 | 63.0 | 18.6 MB | 45.4 MB |
| Germany, car within 20 km | 3.5 | 3.5 | 10.6 | 1.3 MB | 3.3 MB |
| Germany, car, pieces of 256 KiB | 7.7 | 11.5 | 60.0 | 7.0 MB | 17.9 MB |

A German car route reads a quarter of what it did, and a bike route a tenth. What it pays is
rounds: unpacking goes down through the pieces one level of them at a time, where a region
held every level, so a long route takes 6 rounds rather than 4 or 5. Smaller pieces trade
the wrong way: a fifth fewer bytes for more rounds and more waves. Most of what a long route
reads is now the leaves along it, which pieces cannot change: that is the second change
above, and the next to make.

For the planet, sixteen times Germany: about 26, 52 and 60 GB. Two things stand before it
that Germany did not show. The directory is read whole when an archive opens, and it names
every leaf and every snap tile: 2.2 MiB deflated for Germany, so some 36 MiB for the planet,
several times that decoded, which an isolate cannot hold. It has to be read in parts, as a
PMTiles archive's is: *Version 7* below. And the build's own limits, the third to fifth
changes above, were as they had been; *The build, for the planet* below lifts two of them.

### Through blocks

Added the same day, to the same version 6: the second change above, without storing a path
twice. A route read every leaf it crossed because an arc unpacks through records in the
leaves under it. But a path a search finds is a shortest path, so each arc on it is *tight*
the way it is taken, its weight the least between its ends, and so is every arc it unpacks
into. Few arcs are. A second pass over the hierarchy from the top down, the perfect
customization of Dibbelt, Strasser and Wagner, finds the least weight between the ends of
every arc, and so which arcs are tight. The tight arcs whose lower end is in a separator
above the leaves, and everything they unpack into, are all a route can read of the graph
between its ends: the arcs whose lower end is in a leaf belong to the leaves it starts and
ends in, which its search reads whole.

That part is written a second time, in *through* blocks: of each vertex only the arcs marked,
with the shapes of their edges, and a vertex no path passes not at all. They are packed as
pieces are, connected parts of the separator tree from the leaves up, of about
`route build --through` KiB in memory (1,024 by default), leaves and separators together.
The directory names a through block beside each block; unpacking reads those, and a leaf or
a piece whole only for the search.

Switzerland, on the server, with elevation:

| | Before | With through blocks | Through blocks, of the leaves |
| --- | --- | --- | --- |
| car | 206 MB | 237 MB | 29.7 MiB of 91.4 |
| bike | 415 MB | 486 MB | 66.9 MiB of 182.3 |
| foot | 546 MB | 645 MB | 93.8 MiB of 242.1 |

A third of a leaf lies on some shortest path between separators, more for a walker than for a
car, and the archives grow by 15 to 18%. Routes, 300 random ones per row, cold:

| | Rounds | Waves | Reads | Read, mean |
| --- | --- | --- | --- | --- |
| car, before | 4.5 | 6.2 | 28.2 | 2.9 MB |
| car | 3.5 | 4.0 | 16.1 | 1.9 MB |
| bike, before | 4.3 | 5.7 | 26.5 | 5.7 MB |
| bike | 3.9 | 4.4 | 15.8 | 5.2 MB |
| car within 20 km, before | 4.0 | 4.0 | 11.6 | 0.40 MB |
| car within 20 km | 3.4 | 3.4 | 10.2 | 0.28 MB |

A long car route takes a round and two waves less, and reads a third fewer bytes; 300 routes
agree with Dijkstra, and a test holds that a route's line is unbroken across leaves it never
read whole. Germany was not built with them: what they do to a route of 400 km, where the
leaves along it were most of 8.7 MB, is the number still missing, and with it whether larger
through blocks pay.

### The build, for the planet

Also in version 6's build, none of it tried past Switzerland, whose archives came out byte
for byte the same:

- **Shape points are numbered in 64 bits**: the fifth change above.
- **The ground is laid four million edges at a time**, and the ways are dropped once cut
  into edges: the fourth. The travel times are computed on every core, which took
  Switzerland's import from 51 s to 11 s.
- **A part that falls apart into components numbers them once.** Each component filled a
  vector as long as the whole part to number its own vertices, and the planet falls apart
  into millions.

Writing as it encodes, the third change, is not done: `write` still holds an archive whole.
The planet's build was queued behind these on 16 November and taken off before it started.
It ran two days later.

### The planet, built

Built on 2026-11-18 on the same server, in version 6 with the through blocks: the three
profiles in one `route build`, in 3 h 41 and 256 GB of memory. 40 routes per profile agree
with Dijkstra.

The graph is 410,927,715 junctions and 533,667,578 edges, where *The planet* above counted
355 and 455 million from the ways. It is cut into 54,005,629 cells in 59 levels, and
contracts into 1.9 billion arcs. The elimination tree is 874 deep on average and 3,380 at
most, where Germany's is 1,371 and 2,187: the planet's many small parts are shallow.

| | car | bike | foot |
| --- | --- | --- | --- |
| Archive | 46,876.9 MiB | 69,286.7 MiB | 78,646.2 MiB |
| Directory, deflated | 84.2 MiB | 102.3 MiB | 103.3 MiB |
| Pieces | 3,061 | 3,734 | 4,397 |
| Through blocks | 1,761,541 | 1,768,339 | 1,772,507 |
| Snap tiles | 7,187,240 | 9,223,052 | 9,255,435 |

The leaves are 2,229,210, the same for the three. The car's top is 2.9 MiB, 8.0 MiB in
memory, and a search reads, per end, 2.0 blocks of 312.8 KiB. The archives are 49, 73 and
82 GB, or 120, 177 and 201 bytes a junction, where *Version 6* expected 26, 52 and 60 GB
from Germany's 73, 146 and 170 bytes before the through blocks.

They were uploaded beside Switzerland's as `planet-6.{car,bike,foot}.routing` and not
served. The Worker went on reading `switzerland-6`, so a route from Lausanne to Paris
answered that no road joins the two.

**The directory is three times its estimate**: 84 to 103 MiB deflated, not 36. Decoded, a
unit of it is 64 bytes and a tile's entry 24. The car's leaves and tiles alone are then
301 MiB, and the walker's 348, before the separators' units, with the inflated bytes
beside them while they are decoded. An isolate has 128 MB.

**Most through blocks hold nothing.** There are nearly as many as leaves, where a through
block was to stand for many. A part of the graph that no road joins to the rest is a leaf
of its own, under the root, and so a through block of its own, which no path passes: nine
bytes. Switzerland has 10,464 such parts, of three junctions each on average, and a
profile's own besides, the leaves none of its paths pass: of the car's 12,828 through
blocks 11,568 are those nine bytes, and 10,753 of the bike's 10,969. That is 3.8 to 4.1
for a thousand junctions, where the planet has 4.3 through blocks for a thousand. What the
planet's through blocks hold is in a few tens of thousands of them, by estimate
(*Version 7*).

### Version 7

Built 2026-11-18, for the planet: the directory is no longer read whole. It could not be
cut into pages as it stood without costing a route several rounds, so it was taken apart
by what a route asks of it.

**What a route asks.** Three things, at three moments:

1. *Which tile holds this point?* Before anything is read, for each end.
2. *Which blocks does a search from this vertex climb through?* The leaf it lies in and the
   pieces above, once a tile has said which edge the point is on.
3. *Which through block holds this vertex?* While unpacking, once a block has named a
   middle vertex whose record is not at hand.

Version 6 answered the three from memory, so none cost a read. Whatever is not in memory
costs a read the next one waits for: a round, and about 130 ms from a Worker (§10, *Waves*).

**Three designs.**

- **A root and leaf directories, as PMTiles has.** The units in pages by rank and the tiles
  in pages by key, and in memory only the first rank or key of each page: some 2,400 pages
  of 4,096 entries for the planet's car, a root of 50 KiB. Every question is then a page to
  read before the read it is asked for: one before the snap tiles, one before the climb,
  and one before each round of through blocks, of which a Swiss route has one or two. And
  version 6's climb walks from a unit to the one above it, through every level between
  the leaf and the top of a tree of 59, each unit named by the last and most in a page of
  its own: the units would first have to name their pieces outright. A cold route then
  pays three or four rounds over version 6's, and a route that has every page at hand
  none.
- **Version 6's bytes, with an index beside them.** The directory is one deflated stream of
  sorted entries of a fixed size. An index of places to enter the stream, each with the
  32 KiB before it that inflating from there needs, lets a reader inflate one stretch for
  one entry: at a way in for each MiB, 84 of them and 2.7 MiB of index for the car.
  Nothing is built again and nothing but the index is uploaded: its only merit, and a
  real one after a build of 3 h 41. It asks the same questions at the same moments as the
  first design, each for up to a MiB read and three inflated rather than a few KiB, and
  it cannot change the climb, which stays a read for each unit above. It is also a second
  object per archive, whose generation has to match the first's.
- **Each answer where the route comes by the question.** Chosen. The second and third
  questions have small answers once they are asked of the right thing, and only the first
  needs pages.

**The leaf is named by the tile.** A route reads the snap tile of each end before it knows
any vertex. So a tile now lists, beside its edges, the leaves their ends lie in: the ranks
of each and where its block is. The planet has 2.2 million leaves and no directory names
them. The tiles grow by 0.3%.

**The pieces and the through blocks are kept as runs of ranks.** A cell's ranks are one
range, and a piece or a through block is a connected part of the separator tree. So "the
piece that holds this rank, or the first above its leaf" is the same answer for run after
run of ranks: 1.5 to 1.7 runs for each piece and through block, measured on Switzerland,
not one entry for each cell. Each piece names the piece above it, so a climb is a walk in
memory. A search still lists every read before it makes one: the leaf from the tile, the
pieces from the runs.

**Blocks that hold nothing are not written**, nor named: the through blocks no path
passes, and the pieces whose cells were all cut without a separator.

**The tiles are named by pages.** A page names the snap tiles of one tile six zooms up, a
tile of zoom 8 for snap tiles of zoom 14: 4,096 tiles at most, some 100 km across in
Europe, and 65,536 pages for the whole Earth if roads were everywhere. The opened archive
keeps where the pages are. A route reads the page of each end before its tiles, where the
page is not at hand, and a router keeps 1 MiB of pages. That is the one round version 7
adds, to a cold route.

What an opened archive holds no longer grows with the leaves or the tiles, which grow with
the graph, but with the pieces, the through blocks and the pages, which `route build` cuts
by size.

**Switzerland**, built on a laptop from the same extract by version 6 and by version 7,
without elevation, so the archives are smaller than those above. 300 routes of each build
agree with Dijkstra.

| | Version 6 | Version 7 |
| --- | --- | --- |
| Archive, car | 209,274,840 bytes | 209,326,566 |
| Archive, foot | 523,170,994 bytes | 523,353,172 |
| Directory, deflated: car, bike, foot | 259, 281, 298 KiB | 23.7, 4.6, 5.5 KiB |
| Directory, in memory | 1.21, 1.27, 1.30 MiB | 64.6, 11.4, 11.7 KiB |
| Through blocks written | 12,828, 10,969, 10,945 | 1,260, 216, 287 |
| Pages of the tile directory | | 10, of 30 to 40 KiB in all |
| Held once opened, with the top's 8.0 MiB | 9.2 to 9.3 MiB | 8.0 to 8.1 MiB |

The car's directory is the largest because Switzerland's car hardly has a middle: the top's
8 MiB holds nearly every separator above the leaves, and what hangs under it is 763 small
pieces and 1,260 small through blocks. The memory is the size of what is decoded, not a
count of allocations.

Routes, 300 random ones per row, the same in both versions. "Cold" forgets everything
before each route, the pages too; "warm" keeps what the routes before it read, within the
budgets:

| | Rounds | Waves | Reads | Read, mean |
| --- | --- | --- | --- | --- |
| car, version 6, cold | 3.6 | 4.0 | 16.1 | 1.61 MiB |
| car, cold | 4.6 | 5.0 | 17.7 | 1.62 MiB |
| car, warm | 3.6 | 4.0 | 15.9 | 1.42 MiB |
| bike, version 6, cold | 3.9 | 4.2 | 14.8 | 3.79 MiB |
| bike, cold | 4.9 | 5.3 | 15.9 | 3.80 MiB |
| bike, warm | 3.9 | 4.3 | 14.2 | 3.76 MiB |
| foot, version 6, cold | 4.3 | 4.9 | 17.0 | 4.72 MiB |
| foot, cold | 5.4 | 5.9 | 18.6 | 4.73 MiB |
| foot, warm | 4.4 | 4.9 | 16.9 | 4.71 MiB |
| car within 20 km, version 6, cold | 3.4 | 3.4 | 10.1 | 241 KiB |
| car within 20 km, cold | 4.4 | 4.4 | 11.0 | 248 KiB |
| car within 20 km, warm | 3.5 | 3.5 | 9.8 | 237 KiB |

A cold route pays one round, one wave, one or two reads and 7 to 13 KiB: the pages. A warm
one pays nothing: version 6's warm routes took 3.6, 3.9, 4.3 and 3.4 rounds, and read the
same bytes within 1 KiB. The bike's and the walker's make fewer reads than they did,
because through blocks that the empty ones lay between now touch, and are read as one.
Switzerland is ten pages, so an isolate that has answered a few routes there holds them
all. The planet's pages are of the same areas, and an isolate answers the routes of the
readers near it.

**The planet**, built again the same day in version 7, by the same command on the same
server: 3 h 40 and 256 GB of memory, as version 6's. The import took 54 minutes, the order
and contraction 81, and each profile 11 to 16 to customize and write. 40 routes per profile
agree with Dijkstra.

| | car | bike | foot |
| --- | --- | --- | --- |
| Archive | 46,958.3 MiB | 69,401.0 MiB | 78,760.8 MiB |
| Directory, deflated | 318 KiB | 435 KiB | 508 KiB |
| Directory, in memory | 648 KiB | 872 KiB | 1,013 KiB |
| Top, in memory | 8.0 MiB | 8.0 MiB | 8.0 MiB |
| Read to open | 3.2 MiB | 3.6 MiB | 3.8 MiB |
| Held once opened | 8.6 MiB | 8.9 MiB | 9.0 MiB |
| Pieces | 3,058 | 3,722 | 4,385 |
| Through blocks | 14,134 | 20,989 | 25,187 |
| Pages of the tile directory | 5,884 | 6,261 | 6,257 |

Version 6's directories were 84 to 103 MiB deflated and over 300 MiB decoded. These are
under a MiB decoded, a three-hundredth, and what an opened archive holds is the top. The
archives grew by 0.15 to 0.17%: the pages are 18 to 22 MiB and the tiles name their
leaves, where the directory lost 84 to 103 MiB and the empty through blocks 15. By
difference the car's tiles grew by some 160 MiB, 0.9%, three times Switzerland's share:
the planet's tiles are smaller, and each part that stands alone is one more leaf to name.

Before the build these figures were estimated from Switzerland, and the estimates held.
A piece and a through block were taken at 38 and 30 bytes with their runs, and measure 37
and 29: the car's 17,192 blocks have 1.6 runs each. The through blocks were counted on
Switzerland built with `--top 0`, every separator above its leaves in a piece as nearly
all of the planet's are, and scaled by junctions, the planet being 147 times Switzerland:
11,000, 20,000 and 32,000, where the build wrote 14,134, 20,989 and 25,187. The same
scale gave 1,900, 4,400 and 5,700 pieces for the 3,058, 3,722 and 4,385 there are. A page
names 1,200 to 1,500 tiles, as Switzerland's do. Of version 6's through blocks, 1,747,000
held nothing.

What an archive is made of, for the car: 21.7 GiB of leaves, 17.2 GiB of snap tiles,
6.2 GiB of through blocks, 0.8 GiB of pieces. A search reads, per end, 2.0 blocks of
313 KiB by car, 401 KiB by bike and 2.1 blocks of 478 KiB on foot: the leaf and the piece
above it. The most a climb reads is 14 to 16 blocks, 4.5 MiB by car and 11.0 MiB on foot.

**The planet's routes**, asked of those archives on the server, each cold. Single routes
are a process each, whose peak resident memory is given with the archive it opened: a
process that opens the car's archive and answers nothing peaks at 18 MiB.

| | Length | Rounds | Waves | Reads | Read | Here | Peak |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Across Lausanne, car | 5.6 km | 4 | 4 | 9 | 3.4 MiB | 47 ms | 25 MiB |
| Lausanne to Zürich, car | 224 km | 8 | 10 | 28 | 12.1 MiB | 140 ms | 32 MiB |
| Lausanne to Paris, car | 516 km | 7 | 10 | 36 | 16.6 MiB | 196 ms | 37 MiB |
| Lausanne to Paris, bike | 485 km | 8 | 10 | 40 | 25.4 MiB | 307 ms | 43 MiB |
| Lausanne to Paris, foot | 463 km | 8 | 12 | 47 | 27.9 MiB | 164 ms | 46 MiB |
| Lisbon to Helsinki, car | 5,492 km | 11 | 39 | 211 | 105.7 MiB | 660 ms | 35 MiB |
| Cape Town to Cairo, car | 9,707 km | 10 | 21 | 96 | 51.0 MiB | 332 ms | 46 MiB |

`route bench`, random routes between snap tiles, means; warm rows are the same as cold
ones, since random routes over a planet share neither blocks nor pages:

| | Routes | Length | Rounds | Waves | Reads | Read, mean | Read, at most |
| --- | --- | --- | --- | --- | --- | --- | --- |
| foot, within 20 km | 100 | 32 km | 4.0 | 4.0 | 10.4 | 1.9 MiB | 5.4 MiB |
| bike, within 50 km | 100 | 51 km | 4.2 | 4.3 | 11.1 | 2.2 MiB | 7.6 MiB |
| car, within 50 km | 100 | 60 km | 4.4 | 4.5 | 11.7 | 2.2 MiB | 6.1 MiB |
| car, within 500 km | 100 | 538 km | 6.0 | 6.6 | 21.1 | 7.4 MiB | 26.9 MiB |
| car, any distance | 40 | 8,267 km | 10.4 | 25.2 | 120.0 | 61.3 MiB | 148.2 MiB |

- **Lausanne to Paris is answered**: 516 km in 5 h 19 by car, in 10 waves, 1.3 s at 130 ms
  a wave.
- **A route costs more than the same route on Switzerland's archive.** Lausanne to Zürich
  is the same 224.1 km and 2 h 19 in 8 rounds, 10 waves and 12.1 MiB, where Switzerland's
  archive answers it in 4, 5 and 3.2 MiB. The planet's top holds few of the levels above
  the leaves: the search reads a piece of some 300 KiB above each end, and the path
  unpacks down through more levels of through blocks, a round each. A short route reads
  2 MiB where Switzerland's read 0.25.
- **The longest routes are waves, not memory.** A route across a continent is 25 waves and
  61 MiB on average, 54 and 148 MiB at most: 3 to 7 s from a Worker. Its blocks pass
  through one at a time, so Lisbon to Helsinki, 106 MiB read, peaks no higher than
  Lausanne to Paris.
- **Only the largest network answers.** New York to Los Angeles has no route, nor has a
  route across Manhattan, São Paulo, London, Dublin, Sydney, Tokyo, Palermo or Reykjavik,
  by car or on foot. A route starts and ends on its profile's largest strongly connected
  network (`largest_component` in `graph.rs` then), which for an extract of a country leaves
  out a private estate or an island cut by the border, and for the planet leaves out
  every landmass but one: Europe, Asia and Africa, with what bridges join to them, as
  Malmö, Singapore and both banks of Istanbul. The graph has no ferries, and nothing joins
  the Americas. Version 6's archives were the same, tile for tile. *Every network*, next,
  changes it.

**Every network.** Changed the same day, in the build alone. A route may start and end on
the largest strongly connected part of its profile's roads, as before, and on every other
part of at least 200 junctions: a continent across an ocean, an island no bridge reaches.
`GraphHopper` draws the line at the same number, of edges (`prepare.min_network_size`).
What is smaller stays in the graph and is never snapped to, as before: a private estate, a
car park a mistake in the data cut off, where a route would go nowhere and one from the
road beside it goes everywhere.

The other design keeps every part and has a snap tile say which part each edge is of, so
that the two ends of a route are snapped to one part, the nearest they share: OSRM's way,
which also serves a route within an islet of ten junctions. It was not taken. The ends
would be snapped together and no longer one at a time, which the 200 points of a matrix
and the roads of a circuit's area are not; and the tiles and their reader would change
for the islets alone. With the threshold nothing changes but which edges the tiles hold:
between two networks a search climbs to no vertex in common, and answers that no road
joins them, as it did between a road and nothing.

Switzerland has 4 networks by car and by bike, and 2 on foot, where it had one: pieces of
its neighbours' roads that the extract's border cut off. Its archives hold 2, 10 and 1
more snap tiles of 10,397, 13,129 and 14,492; 300 routes agree with Dijkstra, the pairs
drawn within one network; and one random pair of 300 joins two networks and has no route.

The planet, built a third time that day, in 4 h 08 and 256 GB, has 1,564 networks by car,
2,206 by bike and 2,355 on foot, and 40 routes per profile agree with Dijkstra. These are
the archives to serve:

| | car | bike | foot |
| --- | --- | --- | --- |
| Networks | 1,564 | 2,206 | 2,355 |
| Archive | 59,934.2 MiB | 86,860.6 MiB | 98,291.6 MiB |
| Snap tiles | 12,071,666 | 15,083,821 | 15,196,199 |
| Snap tiles, in all | 30,540.3 MiB | 44,156.7 MiB | 48,186.4 MiB |
| Pages of the tile directory | 9,848 | 10,413 | 10,488 |
| Directory, in memory | 741 KiB | 969 KiB | 1.1 MiB |
| Held once opened | 8.7 MiB | 8.9 MiB | 9.1 MiB |

The other networks are two thirds as many tiles again as the largest had, and a quarter
more archive: 63, 91 and 103 GB. The leaves, the pieces and the through blocks are as
they were, since they held every road already; and the directory grew by a tenth, for the
pages. An archive took two to three times as long to write, for its tiles.

Every route that had none is answered, each in 4 rounds and 4 waves: across Manhattan,
São Paulo, London, Dublin, Sydney, Tokyo, Palermo and Reykjavik. And between cities of the
other networks, by car:

| | Length | Rounds | Waves | Reads | Read |
| --- | --- | --- | --- | --- | --- |
| London to Edinburgh | 651 km | 8 | 11 | 40 | 20.2 MiB |
| Tokyo to Osaka | 494 km | 8 | 14 | 62 | 27.3 MiB |
| Sydney to Perth | 3,824 km | 6 | 8 | 34 | 15.1 MiB |
| New York to Los Angeles | 4,460 km | 10 | 24 | 122 | 64.7 MiB |
| Bogotá to Buenos Aires | 6,741 km | 8 | 16 | 80 | 41.6 MiB |
| Anchorage to Panama City | 10,890 km | 11 | 26 | 119 | 62.1 MiB |

Lausanne to Paris and Cape Town to Cairo are what they were, to the read. London to Paris,
Paris to New York and Panama City to Bogotá have no route: no ferry, and no road through
the Darién. Of random pairs of snap tiles, 1 in 100 within 50 km is of two networks, 3
within 500 km, and 35 of 60 at any distance.

**A matrix climbs in batches.** Found on those archives: the tours of 200 places
(`docs/tours.md`) took a process past an isolate's memory. `Router::matrix` kept the
pieces above all its points while they climbed. In Switzerland's archive the top holds
nearly every separator and the pieces are small. In the planet's, each end climbs through
a piece of a MiB or more, and 200 places across a country through a hundred. Now the
points climb a batch at a time, those under the same pieces together, each batch keeping
8 MiB of pieces as stored. 200 places, car unless said, on the server:

| | Peak, before | Peak | Rounds | Waves | Reads | Read |
| --- | --- | --- | --- | --- | --- | --- |
| Within Paris | 45 MiB | 46 MiB | 4 | 5 | 20 | 10.4 MiB |
| Over France | 151 MiB | 57 MiB | 20 | 90 | 510 | 84.2 MiB |
| Over France, foot | 194 MiB | 56 MiB | 34 | 101 | 531 | 146.4 MiB |
| Over Europe | 217 MiB | 47 MiB | 26 | 78 | 413 | 106.3 MiB |
| Over the United States | 172 MiB | 49 MiB | 20 | 86 | 491 | 91.6 MiB |

The peak is the process's, the archive it opened included. Kept all at once the points
climbed in 6 rounds and 65 to 80 waves: a batch costs its own two rounds, and reads again
the highest pieces it shares with the batch before, 5 to 50% more bytes. Within a town
nothing changes. Across a country the matrix is some 90 waves, 12 s from a Worker at
130 ms a wave: the limit of 200 places was set for Switzerland, and is long for a country
of the planet's archives.

**What changed for a caller.** `Router::tiles_within` counts the tiles a rectangle spans,
without reading: version 6 counted those the archive holds, from a directory it no longer
has. So a circuit's limit of 42 tiles is a little stricter where its region reaches over
water. `Router::area` reads the pages of its rectangle before the tiles, a round more
when they are not at hand. `Router::areas`, which `route bench` picks its points from,
reads every page.

**Served.** The three archives went up on 2026-11-18 as `planet-7.{car,bike,foot}.routing`,
in 56 minutes from the server, and the commit that names them in `ROUTING_KEY` reached
`main` once they were whole: `routes.arpentry.com` has answered from them since 23:50.
Version 6's archives, Switzerland's and the planet's, were deleted from the bucket after.
The car's archive of §13 has replaced the three since, on 2026-11-25.
Asked of the Worker from Switzerland, each route once, uncached:

| | Length | Waves | Read | Answered in |
| --- | --- | --- | --- | --- |
| Across Manhattan, car | 7.4 km | 4 | 1.5 MiB | 0.9 s |
| Across London, foot | 3.1 km | 4 | 4.8 MiB | 1.0 s |
| Across Tokyo, car | 7.5 km | 4 | 4.3 MiB | 1.0 s |
| Lausanne to Zürich, car | 224 km | 10 | 12.1 MiB | 1.8 s |
| Lausanne to Paris, car | 516 km | 10 | 16.6 MiB | 3.7 s, the archive opened |
| Lausanne to Paris, foot | 463 km | 12 | 27.9 MiB | 3.4 s, the archive opened |
| New York to Los Angeles, car | 4,460 km | 24 | 64.7 MiB | 5.9 s |
| Lisbon to Helsinki, car | 5,492 km | 39 | 105.7 MiB | 9.0 s |
| London to Paris, car | no route | | | 0.7 s |

The rounds, the waves and the bytes are the server's to the read. A wave is some 0.2 s
with what the Worker computes between two, where §10 measured 130 ms on Switzerland's
archive. The longest route asked, 106 MiB read, was answered: a route's blocks pass
through an isolate one at a time there too. The tours of 200 places over France were
answered in 20.5 s, in 90 waves, and a route asked right after in 1.4 s: the batches hold
in a Worker. 200 places within Paris take 7 to 12 s, nearly all of it the search.

**Not done.**
- **Ferries.** Every network answers its own routes, and none joins two: Britain and the
  continent, Sicily and Calabria. A ferry is an edge like another, with a time of its own.
- **The worst route in an isolate.** The routes asked of the Worker were answered, and
  none was sought for its memory: the worst climb on foot is 16 blocks of 11 MiB as
  stored for one end, some 30 MiB read, and two such ends are half an isolate.
- **A matrix across a country.** Ninety waves for 200 places: fewer places past some
  spread, or the highest pieces kept from one batch to the next.
- **Fewer rounds below a small top.** A route of a few hundred km pays 6 to 8 rounds where
  Switzerland's pays 4: the levels a path unpacks through, one round each.
- **Opening in one read.** The header is read, then the directory and the top: two rounds
  for the first route an isolate answers. A first read of 4 MiB would hold all three.

### Tested on the planet

Asked of `routes.arpentry.com` on 2026-11-20: 4,881 routes over some 310 cities of every
continent, within a town for the three profiles, between neighbouring cities and across a
landmass, and some 1,600 more to find which end of a failure fails, a point routed to
itself saying whether it snaps. 559 were asked of OSRM too
(`routing.openstreetmap.de`), and OpenStreetMap of the ways the two disagree on.

**The Worker held.** No 5xx and no timeout. A wave is 0.2 s: under 100 km a route is
answered in 0.7 to 0.8 s at the median and 1.5 s at the 95th centile, over 5,000 km in 5 s
and 12 s. The most a route read was 152 MiB, and it answered.

**402 routes had none**, 8%, and some 200 came back over three times the straight line.
By cause, the commonest first:

- **No ferry.** Some 250 of the 402 join two landmasses; of the 102 asked of OSRM, 57 take
  a ferry there and 29 have no route there either. Where land joins the two ends by a long
  way round, the route is that way: Tallinn to Helsinki by car is 3,501 km through
  Murmansk, Casablanca to Seville 16,234 km through Egypt and Turkey, and across the
  Bosphorus by bike 4,215 km round the Black Sea.
- **A point far from a road.** 134: a point is snapped within its tile and the tiles
  around it, some 3 km, where OSRM snaps however far.
- **A bicycle that could not be pushed.** 14 routes with none and 33 detours where OSRM
  has an ordinary route. A `footway`, a `pedestrian` street and steps were closed without
  `bicycle=yes`, so a cyclist's roads fell apart wherever cycle tracks meet at a crossing
  drawn as a footway, or a bridge's only path is one: across Tromsø was 174 km, not 6.
  Minsk's roads say `bicycle=use_sidepath` beside plain footways, and no route crossed it.
  Zermatt's streets are `pedestrian`, and no bicycle reached the valley.
- **A time longer than 32 bits.** A sum of arcs stopped at 2³² ms, 1,193 hours, which read
  as closed: Cairo to Cape Town on foot had no route, though each of its eleven legs has
  one. Any walk past some 5,900 km, and the longest rides.
- **A network under 200 junctions.** Funafuti, the capital of Tuvalu, has no route by
  car, nor has the part of Taveuni west of the 180th meridian, where OpenStreetMap's ways
  end and start again.
- **Two networks joined one way.** Singapore to Johor by bike is answered, and Johor to
  Singapore is not.

Of 86 ordinary car routes, the median is OSRM's length to the percent and 0.81 of its
time: no turn costs here. Seven are over 20% shorter, of which two take ways that turn
restrictions bind. A walker and a cyclist take `trunk` roads here and not there, which is
most of where their routes are much shorter.

**Changed since**, in the reader and the profile:

- **A route's time is 64 bits**, summed from arcs that stay 32 (`Found` in `search.rs`).
  The archives are read as they are. One arc is still at most 1,193 hours: a shortcut
  longer than that saturates when the hierarchy is customized, and none was looked for.
  A matrix keeps its times in 32 bits, and leaves out a pair further apart.
- **A bicycle is pushed** where it may not be ridden and a walker may go, at 4 km/h and 2
  on steps, climbing as a walker does: footways, pedestrian streets, steps, a one-way
  street against its direction, a way tagged `bicycle=dismount` (`pushed` in
  `profile.rs`). `bicycle=no` and `use_sidepath` still close a way, and a mountain trail.
  This is in the archives' weights, so it is served once they are built again, and once a
  bike's archive is served again: since 2026-11-25 a car's alone is.

Switzerland built with it, without elevation: the bike's archive is 450.3 MiB, and 600
routes of the bike's and 600 of the walker's agree with Dijkstra. Zermatt to Lausanne by
bike, which had no route, is 176.1 km where OSRM rides 178.0, and Geneva to Zermatt
234.3 km for 215.7.

## 13. From Overture's segments

The Overture flavor of the map (`docs/planet.md`) is drawn from what Overture Maps
publishes and nothing else, and so are its routes: `route build <directory> <output>
--overture` reads the graph from the `segment` type of Overture's transportation theme
(`overture.rs` in the crate) where `route build <pbf>` reads OpenStreetMap's planet. Only
the import differs. The profiles, the order, the hierarchy, the archive and its reader are
the ones above, and an archive does not say which import made it.

```sh
arpentry-basemap route build inputs/overture/<release>/themes/type=segment routing \
    --overture --elevation inputs/mapterhorn/planet.pmtiles --check 40
```

The directory is searched for `.parquet` files, read in the order of their paths, a row
group at a time on every core. Of Overture's types `segment` is the only one read.

### The graph

A segment names its `connectors`, the places other segments meet it, each with the
fraction of the segment's length it is at. Two segments join where they name one
connector, so the connector's identifier is the junction, and the segment's own line says
where it is: the `connector` type, which is those points again, is not downloaded.

A segment is not an edge. It runs through connectors, and it says its bridge, its one-way
stretch or its speed limit of a part only, `between` two fractions. So a segment is first
cut wherever something a profile reads changes, and each piece is then what a way is to
the other import: a line some of whose points are named. A connector named twice among
the pieces kept, or at the end of one, is a junction; one named once along the way, by a
railway or a road left out, is only shape.

The fractions are of a length measured on the WGS 84 ellipsoid. Measured so, every one of
the 1,551,828 connectors and ends of rules of the test region falls within a centimetre
of a point of its segment's line: Overture cuts at points, and none has to be made up.
Measured on a sphere, as the rest of the crate measures, 4,278 fall more than half a
metre from any point and 66 more than two metres, because a sphere shortens a metre going
north by other than a metre going east and a segment turns.

A piece is translated into the OpenStreetMap tags the profiles read, so the rules of §5
are stated once. Overture's road classes are OpenStreetMap's `highway` values, a link
being a flag (`is_link`); a restriction that names a heading is `oneway`, and the others
are `access` or the key of the mode they name, with OpenStreetMap's values under
Overture's names (`as_private` is `private`, `at_destination` is `destination`,
`for_forestry` is `forestry`); `speed_limits` is `maxspeed`, miles converted; `is_bridge`
and `is_tunnel` draw an edge straight over the terrain; `is_under_construction` and
`is_abandoned` leave a piece out. A restriction that holds at some hours, for vehicles of
some weight or height, or for lorries or buses alone is not read, as OpenStreetMap's
`:conditional` tags and `maxweight` are not.

### What Overture does not say

Overture keeps of OpenStreetMap what its schema has a place for. Counted on the test
region, the box 6.0 to 7.3°E and 46.1 to 47.0°N of release 2026-11-18.0 (497,202 roads,
72,239 km, made from OpenStreetMap's planet of 2026-11-07), against the 389,452 `highway`
ways of the OpenStreetMap extract of Vaud:

| OpenStreetMap says | Ways | Overture says | So here |
| --- | ---: | --- | --- |
| `junction=roundabout` without `oneway` | 1,587 | nothing: 3,342 of the 3,654 segments of a roundabout, 50 km, name no heading | a roundabout is driven and ridden both ways round |
| `oneway=yes` with `oneway:bicycle=no` | 1,160 | the one-way, for everyone | a bicycle is pushed against the street, at 4 km/h, where it may be ridden |
| `cycleway=opposite*` | 302 | the same | the same |
| `tracktype=grade3` to `grade5` | 17,414 | `road_surface`, on one track in four | a track's `dirt` is read as `grade4` and its `unpaved` as `grade3`; the others are ridden at a track's full 12 km/h |
| `access`, `vehicle` or `motor_vehicle` `=agricultural` | 1,356 | nothing | a farm road is open to everyone |
| `sac_scale` past `hiking` | 2,160 | nothing | a mountain trail is ridden, and the 115 alpine routes are walked |
| `mtb:scale` | 2,010 | nothing | the same |
| `bicycle=dismount` | 2,979 | nothing | ridden, not pushed |
| `bicycle=use_sidepath` | 98 | nothing | ridden |
| `motorroad=yes` | 60 | nothing | walked and ridden, where its class is |
| `highway=construction` without `construction=*` | 27 segments | class `unknown`, and no flag | a road no one has built yet is a road of unknown class |

Nothing is assumed in place of what is missing but the surface of a track: a tag Overture
does not carry is a tag the way does not have. Of the tracks OpenStreetMap gives both a
`tracktype` and a surface, two in three that Overture calls `dirt` are `grade4` or
`grade5`, and those it calls `unpaved` spread from `grade2` to `grade5` around `grade3`.

The roundabouts are the loss that shows. A car's time barely changes, since the wrong way
round is seldom much shorter, but the line turns left across one. Nothing in a segment
says it is part of a ring, and guessing from the shape was not tried.

Overture adds roads too. 10,439 segments of the region, 609 km, come from TomTom, with a
median length of 43 m: 7,990 are stubs that leave an OpenStreetMap road and end, 1,647
join two, 802 touch none. All but 24 are of class `unknown`, and none says anything else. A road of class
`unknown` is read as `highway=road`, which the map's Overture flavor draws it as: 20 km/h
by car, 12 by bicycle, 5 on foot. The roads under construction above are in that class
with them.

Not read from either source: turn restrictions (Overture's `prohibited_transitions`, on
4,201 segments here), barriers, ferries. Overture leaves out what the profiles leave out
of OpenStreetMap: a `highway` that is an area, a platform, a corridor.

### Routes compared

Built on a laptop for the test region with elevation, and from the OpenStreetMap extract
of Vaud of 2026-10-27, which covers less ground and is eleven days older than the planet
Overture read:

| | From Overture | From OpenStreetMap |
| --- | ---: | ---: |
| Vertices | 673,047 | 542,124 |
| Edges | 846,751 | 678,359 |
| Networks: car, bike, foot | 3, 1, 1 | 4, 2, 1 |
| The whole build | 23 s | 23 s |
| Memory at most | 1.4 GB | 1.0 GB |
| Archives: car, bike, foot | 61.9, 125.5, 127.8 MiB | 46.3, 94.4, 99.0 MiB |

2,000 routes per profile of the archives made from Overture agree with Dijkstra on the
graph (`--check 1000`). Then 1,000 routes per profile between random points of the middle
of the canton (6.35 to 6.80°E, 46.52 to 46.75°N), asked of both. Every one has a route
from both. A route's time from Overture over its time from OpenStreetMap:

| | Car | Bike | Foot |
| --- | ---: | ---: | ---: |
| Routes whose ends snap within 5 m of each other | 895 | 883 | 890 |
| Of those: median ratio | 0.9998 | 0.9976 | 0.9999 |
| within 1% | 95.2% | 75.9% | 83.4% |
| within 5% | 99.4% | 96.3% | 97.5% |
| over 5% shorter from Overture | 0.4% | 3.5% | 2.0% |
| over 5% longer from Overture | 0.1% | 0.2% | 0.4% |
| Of all 1,000: within 5% | 95.2% | 93.7% | 94.6% |

One route in nine starts or ends elsewhere, on a road of TomTom's or one mapped since
October. Of the others, the routes that differ are shorter from Overture more often than
longer, which is the table above at work. The most different of each profile were looked
at where the two lines part:

- a car route 13% shorter along a service road tagged `motor_vehicle=agricultural`;
- a car route of 17.5 km for 21.5 over a bridge tagged `highway=construction`, due to
  open in 2024 and of class `unknown` in Overture;
- a car route 12% shorter through a road of TomTom's that joins two streets;
- a walk of 4.9 km for 8.7 along farm roads tagged `access=agricultural`;
- a ride 17% shorter over tracks of `grade3` and a path with a `sac_scale`, neither of
  which Overture gives a surface.

### For the planet

Built since, for a car: `planet-overture.routing` is the archive the routes Worker has read
since 2026-11-25. What its build took was not recorded here. Six routes were asked of the
service on 5 December 2026, once each, of a function that had not yet opened the archive, a
file of 60.4 GiB. The time is the whole request as the client saw it:

| Route | Distance | Rounds | Waves | Reads | Read | Time |
| --- | --- | --- | --- | --- | --- | --- |
| Across Lausanne | 3.3 km | 4 | 4 | 9 | 3.3 MiB | 1.3 s |
| Lausanne to Zürich | 224 km | 8 | 9 | 30 | 14.2 MiB | 2.3 s |
| Lausanne to Paris | 517 km | 7 | 10 | 34 | 17.7 MiB | 2.8 s |
| Lausanne to Berlin | 1,054 km | 10 | 18 | 72 | 35.5 MiB | 5.6 s |
| Lisboa to Helsinki | 5,498 km | 13 | 41 | 206 | 108.3 MiB | 13.5 s |
| Lisboa to Beijing | 11,829 km | 13 | 49 | 253 | 129.5 MiB | 12.5 s |

What follows was written before it. The import holds every point of every piece at 8 bytes
and every mention of a connector twice, at 48 bytes, where the OpenStreetMap import holds
every node of every way at 8 bytes, once as its identifier and once as its position; on the
test region the whole build peaked at 1.4 GB, for 1.0 from an extract of less ground. The contraction, which was the 256 GB of §12, is the same code over a
graph of Overture's size: the two regions above differ in extent, so they do not say how
much larger than OpenStreetMap's that is.

## Sources

- Geisberger, Sanders, Schultes, Vetter, *Exact Routing in Large Road Networks Using
  Contraction Hierarchies*, Transportation Science 2012 (including mobile CH):
  https://publikationen.bibliothek.kit.edu/1000028701
- Bast et al., *Route Planning in Transportation Networks* (survey, 2015):
  https://arxiv.org/abs/1504.05140
- Dibbelt, Strasser, Wagner, *Customizable Contraction Hierarchies*:
  https://arxiv.org/abs/1402.0402
- Bläsius et al., *Customizable Contraction Hierarchies, A Survey* (2025):
  https://arxiv.org/abs/2502.10519
- Gottesbüren et al., *Faster and Better Nested Dissection Orders for CCH*
  (InertialFlowCutter): https://arxiv.org/abs/1906.11811
- Delling et al., *Customizable Route Planning* (SEA 2011):
  https://www.microsoft.com/en-us/research/wp-content/uploads/2011/05/crp-sea.pdf
- Delling et al., *Hub Label Compression*:
  https://www.microsoft.com/en-us/research/wp-content/uploads/2013/01/paper21.pdf
- Abraham et al., *HLDB: Location-Based Services in Databases*:
  https://www.microsoft.com/en-us/research/wp-content/uploads/2012/06/MSR-TR-2012-59.pdf
- GraphHopper deployment numbers: `docs/core/deploy.md` in
  https://github.com/graphhopper/graphhopper
- Valhalla tiles: https://valhalla.github.io/valhalla/concepts/tiles/ and
  https://github.com/tobilg/valhalla-wasm
- Workers limits: https://developers.cloudflare.com/workers/platform/limits/ and the
  subrequest change: https://developers.cloudflare.com/changelog/2026-02-11-subrequests-limit/
- R2 pricing: https://developers.cloudflare.com/r2/pricing/
- Workers Cache: https://blog.cloudflare.com/workers-cache/
