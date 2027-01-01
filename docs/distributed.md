# The distributed build

This document specifies how the archive of the world is built on many machines that share a
bucket instead of a disk. Where a number is measured it says so, and where it is
extrapolated it says so too.

**None of it is built.** This is a design. The bucket, the runs, the parts, the extracts, the
`group` shape, the `plan` and `build` commands, the `--cell` and `--top` flags and
`scripts/identity.sh` do not exist, and the signatures given for them are Rust sketches:
names may move when the code is written, but the contracts should not. What exists is what
the design starts from: the local commands of §1, `ReadAt` and `Http` in `arpentry-io`, the
`map`, `join`, `partition` and `whole` recipes, and the writers of collections and archives,
each of which makes one whole file. The world has been built with those since this was
written, on one large machine (`docs/planet.md`, `docs/planet-next.md`).

It builds on `docs/pipeline.md`, whose terms it uses throughout: collections, recipes and
their shapes, the map document, rendering, staleness.

## 1. The goal

One PMTiles archive of the world, drawn as `crates/arpentry-basemap/map/map.js` draws it:
the OpenStreetMap data rendered by the document, with the land's hillshade and contours and
the sea floor's depths and isobaths in every tile, at zooms 0 to 14. It is the archive these
commands make for an area today:

```sh
arpentry-relief mapterhorn.pmtiles data/terrain.pmtiles
arpentry-relief --relief bathymetry gebco.pmtiles data/bathymetry.pmtiles
arpentry-basemap import planet.osm.pbf data
arpentry-basemap import water_polygons.shp data              # and the simplified ones
arpentry-basemap derive map/map.js data
arpentry-basemap export map/map.js data world.pmtiles --maxzoom 14
```

The distributed build makes it with the work spread over machines, which read and write
objects in a bucket (R2) instead of files on one disk. Zooms past 14 are the subject of
`docs/serving.md`, not of this document.

Two requirements shape everything below:

1. **The local commands stay.** They keep their arguments and their outputs, and they remain
   how a map is developed and how an archive of a small area is made.
2. **The same bytes.** For a given document and given inputs, the distributed build of an
   area writes the same archive, byte for byte, as the local commands. Switzerland is where
   this is checked (§12).

## 2. Where the cost is

Measured on the Swiss extract (`switzerland-latest.osm.pbf`, 522 MB), release build, on a
laptop with 10 cores and 32 GB, 2026-10-15:

| Stage | Output | Wall | CPU | Peak memory |
| --- | --- | --- | --- | --- |
| import | `osm.points`, `osm.lines`, `osm.areas`: 1.2 GB | 29 s | 99 s | 0.96 GB |
| derive | 126 collections | 109 s | 641 s | 3.5 GB |
| terrain traced, zooms 0 to 12 | 2,619 tiles, 76 MB | 12 s | 42 s | |
| export, zooms 0 to 14 | 39,369 tiles, 787 MB | 27 s | 85 s | |
| export of open Atlantic (4° by 4°), zooms 0 to 14 | 51,782 tiles, 12.5 MB | 1.3 s | 1.9 s | |

Peak memory is the process's own footprint; its resident size also counts the mapped
collections, 8.9 GB for the derive. Per tile, tracing a tile of the Alps costs 16 ms of CPU,
rendering a Swiss tile 2.2 ms, and a tile of open sea 36 µs, since the sea's tiles stretched
from one floor are mostly the same bytes and are compressed by comparison (`compressed` in
`crates/arpentry-pipeline/src/export.rs`).

Extrapolated to the world, by rule of three. `docs/planet-next.md` has what the build on one
machine measured since; the figures here are the ones the design was made with:

- **Import.** The planet's PBF is about 150 times Switzerland's: some 4 core-hours, about
  180 GB of collections, and the locations of some ten billion nodes at 16 bytes each, about
  160 GB of scratch.
- **Derive.** About 27 core-hours. Its memory grows with the data, because a chain level is
  a `whole` recipe that holds every input at once (pipeline.md §8): the Swiss 3.5 GB would
  be several hundred gigabytes.
- **Terrain.** Zooms 0 to 12 are 22 M tiles; at the Alps' rate, 100 core-hours. This is an
  upper bound, since most of those tiles are sea or flat land.
- **Export.** Zooms 0 to 14 are 358 M tiles. The sea, about seven tenths of them, costs some
  2.5 core-hours; the land's 100 M tiles at most 60 at the Swiss rate, since most land holds
  far less than Switzerland.

So the compute is at most a few hundred core-hours, which one large machine could spend in
a day. What strains one machine is the rest. The chains need their inputs in memory.
The disk would hold the planet's PBF, its node locations, its collections, the elevation,
and the archive with its staging copy, all at once. A server of 64 cores and 503 GB of memory
held it all in November 2026 (`docs/planet.md`). And a failure loses the stage it happens in:
a 9.4 GB staging file left by an export that was interrupted is one such loss. The
distributed build exists for those three: no machine holds more than its share of the world,
and a failure costs one task.

## 3. Invariants

These hold everywhere, and the rest of the document relies on them.

1. **The local build is the distributed build with one part.** Every step that joins the
   work of many tasks, a collection from runs (§6) or an archive from parts (§8), is the
   code the local writer runs, generalized to many inputs, and the local writer calls it
   with one. The two builds share their code down to the last byte written, so identity is
   a property of the design. The check of §12 confirms it; it does not establish it.
2. **A task is a function of the bytes it reads.** Run it twice, on another machine, or
   again after a crash, and it writes the same bytes.
3. **Order comes from the data, never from timing.** Everything placed in an output is
   placed by a key: a tile by its id, a feature by its storage order, a generalized feature
   by its group and its first member (§7). Which task finished first decides nothing.
4. **Objects are immutable.** An object is written whole or not at all, and never changes.
   A task's outputs are named by its plan and its name, so writing them again writes the
   same bytes under the same keys, and a rerun finds what is already done.
5. **The document is evaluated once.** The plan evaluates `map.js`, with its environment,
   and stores the JSON. Tasks read the JSON and never evaluate a module, so an
   `ARPENTRY_THEME` set on one worker changes nothing.
6. **One build.** Every task of a plan runs the same binary, built for one target. Floating
   point is deterministic for one binary, but the projection calls the platform's `tan`,
   `ln`, `exp` and `atan` (`crates/arpentry-collection/src/mercator.rs:25`), whose last bit
   is the platform's to choose. Identity is claimed between builds for the same target, not
   between a Mac and a Linux worker.

Invariants 2 and 3 already hold of the local pipeline. On 2026-10-15 a fresh import and
derive of the Swiss extract reproduced, file for file, the `features`, `index` and `ids` of
every collection compared (`osm.areas`, `osm.points`, `landuse`, `building`, and the zoom
12 levels of three chains) as they were written from the same file on 2026-09-27; and an
export from each data directory gave the same archive (`cmp`).

## 4. Terms

| Term | Meaning |
| --- | --- |
| **Bucket** | Where tasks read and write: R2 in production, a directory in tests. |
| **Object** | One immutable file in the bucket, read by range. |
| **Plan** | The tasks of one build, what each reads and writes, and what each waits for. |
| **Task** | One command run on one machine: it reads objects and writes objects. |
| **Runner** | Whatever starts tasks: a process pool on one machine, or a fleet. |
| **Cell** | A tile at the plan's cell zoom, naming a piece of the world a task works on. |
| **Shard** | A range of a collection's storage order, naming a piece of a collection. |
| **Run** | What a derive task writes: features in storage order, not yet a collection (§6). |
| **Part** | What a render or trace task writes: tiles in tile id order, not yet an archive (§8). |
| **Extract** | The slice of a collection or an archive that a task needs, on its local disk (§5). |

## 5. Tasks are local commands

What keeps the local build in place is this: a task is one of the existing commands, given
a few new flags, run over local files. The runner, not the command, deals with the bucket.
For each task it:

1. fetches what the task reads into a local directory, whole objects or extracts;
2. runs the command over that directory, as a developer would;
3. puts what the command wrote, and then marks the task done.

`export` renders a cell with the code that renders the whole map, from a data directory
that happens to hold only the cell's features. Nothing in the renderer knows the build is
distributed.

### The bucket

```rust
/// Immutable objects addressed by key: R2 through the S3 API, or a directory.
pub trait Bucket: Send + Sync {
    /// The object's length, or `None` where there is no object.
    fn len(&self, key: &str) -> io::Result<Option<u64>>;

    /// The bytes of `range` of the object.
    fn read(&self, key: &str, range: Range<u64>) -> io::Result<Vec<u8>>;

    /// Stores the file as the object, whole or not at all. One task writes a key, so an
    /// object already there is what this task would write, and storing it again succeeds.
    fn put(&self, key: &str, file: &Path) -> io::Result<()>;
}

/// One object, as the positioned reader every format in this tree is stated over.
pub struct Object<B> { bucket: B, key: String }

impl<B: Bucket> ReadAt for Object<B> { … }
```

It lives in `arpentry-io`, beside `ReadAt` and `Http`. `Directory` and `S3` are its two
implementations, the second behind a feature. R2 charges nothing for what is read out of
it, so a worker can run anywhere.

### Extracts

A tile reads the features that meet its buffered area at its zoom, and nothing else. So a
task that renders a cell needs, of each collection, only the features meeting the cell's
area grown by the buffer, at the zooms it renders. An extract copies exactly those:

```rust
impl Collection {
    /// Copies into `dir` the features of the collection read from `source` that `select`
    /// names: their records as stored, under the collection's own keys, with their
    /// identifiers.
    ///
    /// Over any area inside a selected area and any zooms inside its zooms, `query` on the
    /// extract answers what `query` on the whole collection answers, in the same order.
    pub fn extract(source: impl ReadAt, select: Select, dir: &Path)
        -> Result<Collection, CollectionError>;
}

pub enum Select {
    /// Every feature whose envelope meets the area and whose zoom range meets the zooms.
    Area { area: Rect, zooms: Zooms },
    /// The features at these positions of the storage order.
    Positions(Range<u64>),
}
```

The contract holds because a query answers in storage order (the packed tree yields leaves
"in increasing order", `crates/arpentry-index/src/packed.rs:218`), and an extract keeps the
storage order of what it copies and copies the records unchanged, under the whole
collection's table of keys, so that no record is renumbered.

An extract reads few ranges. Storage order is the Hilbert key of a feature's centre on the
grid of the whole world (`order` in `crates/arpentry-collection/src/writer.rs`), and a Hilbert curve
visits each quadrant of each level of the quadtree in one stretch. So the features centred
in a cell are one contiguous run of the `features` file, and their entries one run of the
index's leaves. The features reaching into the cell from outside, and the index nodes above
the leaves, are a few more ranges.

An archive is extracted the same way: `arpentry_pmtiles::extract(source, cell, zooms, path)`
writes the tiles under a cell at those zooms, and its ancestors, which a relief stretched
past its depth is cut from (`Overzoom`). The elevation a tracer reads is extracted as the
tiles under the cell and under the ring of tiles around it, because a tile is traced from a
grid with a border (`trace_grid` in `crates/arpentry-relief/src/relief.rs`).

## 6. Collections from runs

`CollectionWriter::finish` does four things in one call: it sorts the records added into
storage order, by Hilbert key and then identifier; it renumbers the keys into sorted order;
it packs the index over the sorted records; and it writes the identifiers sorted. The first
step is the one every task can do on its own. So it is split off:

```rust
impl CollectionWriter {
    /// Sorts what was added into storage order and writes it as a run: a collection's
    /// features, not yet joined with the other runs of the collection.
    pub fn finish_run(self, path: &Path) -> Result<Run, CollectionError>;

    /// As today: the run of everything added, assembled on its own.
    pub fn finish(self, provenance: Option<Provenance>) -> Result<Collection, CollectionError>;
}

/// Merges runs into a collection: their features in storage order, their keys renumbered
/// into the sorted union of their keys, the index packed over them, and the identifiers
/// sorted. Refuses an identifier two runs hold.
pub fn assemble(runs: &[impl ReadAt], dir: &Path, provenance: Option<Provenance>)
    -> Result<Collection, CollectionError>;
```

Each run is sorted by the collection's own key, so assembling is a merge that streams: it
holds a cursor per run and the index's upper levels, never the collection. A record is
re-encoded in its key numbers alone; nothing else in it depends on the run it came from.
With one run there is nothing to renumber, so the run's file becomes the collection's
`features` as it is, and the local writer writes no more than it writes today.

**Identifiers assigned at assembly.** A `group` recipe numbers its outputs in output order,
as `whole` does (§7). A task cannot know where its outputs start in that numbering, so it
writes provisional identifiers, the rank of the output's component shifted left by 32 plus
the output's position within it, and assembly maps them to final ones from the counts every
task reports. The map preserves order, so neither the storage order nor the order of `ids`
moves.

## 7. Recipes across machines

Each recipe shape spreads in its own way. Every task writes a run, and each recipe's runs
are assembled into its collection.

| Shape | Tasks | Each reads | Identifiers |
| --- | --- | --- | --- |
| `map` | one per shard of the input | the shard: `Select::Positions`, one range | the input's |
| `join` | one per shard of the input | the shard, and each probe over the shard's envelope grown by `reach` | the input's |
| `partition` | one per cell, the cell zoom no deeper than the partition zoom | each input over the cell grown by `buffer` | the tile's, as now |
| `whole` | one | every input, whole | output order |
| `group` | prepare per shard, link once, merge per bin | below | output order, at assembly |

A `whole` recipe runs on one machine with every input in its memory, because it says it
needs them. Once its chains move to `group`, the basemap has one left, `ocean.simplified`,
over a file that is small for the planet too; and the gazetteer's merge is one, a
`whole_stored` that reads its input from where it is stored.

### The `group` shape

A chain level is a `whole` recipe because fusing neighbours depends on what is around a
shape (`crates/arpentry-pipeline/src/chains.rs`, `add`), except in an area chain declared
`piecewise`, whose levels are partitions and spread as those do. But what a level computes is
narrower than everything at once. It is a concatenation of independent pieces, and the code
already says which:

- the features fall into groups by their `by` value, kept in a `BTreeMap` (`Level::groups` in
  `chains.rs`), and each group is merged on its own;
- `merge_areas` splits a group's polygons into components, "the transitive closure of
  overlapping widened envelopes", each widened by the dilation times the mitre limit, and
  unites each component on its own, in the order of its first polygon
  (`components` in `crates/arpentry-generalize/src/merge.rs`);
- `merge_lines` joins two lines only where exactly two ends meet, and returns the joined
  lines in the order of the first line of each (`crates/arpentry-generalize/src/lines.rs:9`).

The `group` shape states that structure, so that the engine can use it:

```rust
recipes.group(name, input, version, Group {
    /// What a feature contributes: the key it is grouped by, and the members it enters
    /// as, or nothing. Per feature, so it runs as a map does.
    prepare: |f: &FeatureRef| -> Option<(String, Vec<Member>)>,
    /// Which members of one key belong in one call.
    link: Link,
    /// One component of one key, its members in storage order; the outputs, in order.
    merge: |key: &str, members: Vec<Member>| -> Vec<Feature>,
});

pub enum Link {
    /// Members whose envelopes, each grown by this many metres, overlap, directly or
    /// through others, are one component.
    Reach(f64),
    /// Lines that meet, bit for bit, at a point where exactly two ends of the key lie are
    /// one component: what `merge_lines` would join.
    Ends,
    /// Every member is a component of its own: a level that simplifies but does not merge.
    None,
}
```

The outputs are ordered by key, as text; then by the position of the component's first
member; then as `merge` returned them. They are numbered in that order. A member is what the
merge works on, with what it needs to know of the feature it came from. At an area level
that merges, that is one polygon of the simplified feature, since `merge_areas` links
polygons and not features, with what the agreement of kept attributes reads of its feature.
At a level that does not merge, it is the feature's whole shape.

As far as the code reads, this is the order both chain kinds produce today. If so, the
chains can move from `whole` to `group` without changing a byte of their collections, and
§13 step 5 checks that they don't.

A level runs as four steps:

1. **Prepare.** Tasks over shards of the input write the members as runs, each member with
   its key, its position, and its envelope or its ends.
2. **Link.** One task reads only those, about 24 bytes a member and no geometry. It finds
   the components, by a sweep over grown envelopes for `Reach` or a table of ends for
   `Ends`; ranks them; and packs them into bins of similar cost.
3. **Merge.** A task per bin reads its members, calls `merge` once per component, and
   writes a run with provisional identifiers and the count of each component (§6).
4. **Assemble** the collection.

On one machine the same four steps run in one process. Memory is then bounded by the
largest component and the link's table, not by every input, which a Europe build needs
whether or not it is distributed.

## 8. Archives from parts

`Writer` decides an archive's layout as tiles arrive: a content seen before, by the xxh3
hash of its bytes (`crates/arpentry-pmtiles/src/writer.rs:146`), is stored once; a run of
tiles sharing a content is one entry; the directories and the header are derived from the
entries at `finish`. Every one of those decisions depends only on the sequence of
`(tile id, hash, length)`, not on the bytes. So the decisions move out of `Writer` into one
layout that two writers share:

```rust
/// Tiles in tile id order, staged for an archive that other parts complete.
pub struct PartWriter { … }

impl PartWriter {
    pub fn create(path: impl AsRef<Path>) -> Result<Self>;
    /// Adds a tile, after every tile added so far in tile id order.
    pub fn add_tile(&mut self, coord: TileCoord, tile: &[u8]) -> Result<()>;
    pub fn finish(self) -> Result<()>;
}

/// Lays parts end to end into one archive, in the order given, as `Writer` lays out the
/// tiles it was given in that order: each content stored once, runs collapsed, the
/// directories and the header derived.
pub fn assemble(parts: &[impl ReadAt], settings: &Settings, path: &Path) -> Result<()>;
```

A part holds each tile's id, length and hash, followed by the bytes. Assembling reads the
entries of every part first and decides the layout from them alone, as `Writer::add_tile`
does in that order; then it copies each content once, part after part. The same sequence
gives the same layout, and so the same archive. The table of contents it keeps is a few
bytes per distinct content: today's `world.pmtiles` holds 35 M of them for 357 M tiles.

`Settings` are the tile type, the compressions, the metadata, the bounds and the centre:
what `export` sets on its writer (`crates/arpentry-cli/src/export.rs`). The plan
computes them as `export` does, so the header and the metadata come out the same as well.

**The order of the parts.** Tile ids are ordered by zoom, and then along a Hilbert curve
within the zoom. So a cell's tiles at the cell zoom, or at any deeper one, are one
contiguous stretch of that zoom's ids, and the cells' stretches come in the order of the
cells' own ids. The archive is therefore:

1. the *top* part: every zoom shallower than the cell zoom, over the whole area;
2. then, for each zoom from the cell zoom to the deepest: every cell's tiles at that zoom,
   cells in tile id order.

Assembling reads each cell's part once per zoom, at one offset.

## 9. Rendering and tracing by cells

`export` gains two ways of being told to do less:

```sh
arpentry-basemap export document.json data top.part  --top 7
arpentry-basemap export document.json data cell.part --cell 7/66/45
```

The first renders the zooms shallower than 7 over the export's area; the second, zoom 7
and every deeper zoom, over the cell's share of the area. Both write a part rather
than an archive, since an archive is what parts become. Both read the document as the plan
stored it, evaluated. `arpentry-relief` gains the same two flags.

Why the parts, laid end to end, are what `export` writes:

- `export` renders, zoom by zoom, the tiles of its coverage that meet its area, in tile id
  order, and writes those that hold something (`crates/arpentry-pipeline/src/export.rs`).
- Every tile at the cell zoom or deeper lies in exactly one cell, and at each zoom tile id
  order is cell order and then the order within the cell.
- A tile's bytes depend only on the features meeting its buffered area at its zoom, and on
  the relief tiles it is made from (pipeline.md §2, invariants 3 and 4). The cell's
  extracts hold every one of them.

The extracts a cell's task reads are each collection the document reads at those zooms,
chain levels included, over the cell grown by the tile buffer at the cell zoom (256 of 4096
units, a sixteenth of the cell's width), with `Select::Area` limited to the zooms rendered;
and each relief archive's extract under the cell. The top part's extracts are the same over
the whole area, at the zooms shallower than the cell zoom. Those hold the low chain levels
and the features ranked to low zooms, which are small.

`arpentry-relief` traces every tile of its box at every zoom in tile id order (`tiles` in
`crates/arpentry-relief/src/main.rs`), each from the elevation around it alone, so the
same argument holds for tracing.

**Cells and balance.** The plan picks the cell zoom: 7 for the world, which makes 16,384
cells; 9 for Switzerland, about thirty. The work per cell is uneven: a Swiss tile costs
sixty times a tile of open sea, and a cell of open sea holds nothing else (§2). So the plan
estimates each cell's cost from the number of index entries meeting it, which the index's
upper levels answer in a few small reads, and packs cells into tasks of similar cost. A
task renders several cells and writes a part for each.

## 10. The plan

```sh
arpentry-basemap plan map/map.js --bucket r2://arpentry-build --inputs inputs.json \
    --maxzoom 14 --cells 7
```

`plan` does what the local commands decide on their own, once, for every task:

- It evaluates the document and stores its JSON (invariant 5). The relief archives the
  document names become keys in the bucket. They are the only part of the document a plan
  rewrites, and they do not reach the archive.
- It reads the headers of the collections already in the bucket and leaves out the recipes
  that are fresh, by the rules of pipeline.md §12.
- It writes the tasks: for each, the command, what it reads (objects or extracts), what it
  writes, the tasks it waits for, and what kind of machine it needs (§11).

Some tasks depend on data that does not exist yet: the shards of a collection not yet
derived, or the bins of a link not yet run. The plan holds those as templates, *one task per
shard of X* or *one task per bin of Y*, which are expanded when their input appears.

The keys, in one bucket for builds, apart from the one the Workers read:

```text
inputs/planet.osm.pbf, inputs/water_polygons/…, inputs/mapterhorn.pmtiles, inputs/gebco.pmtiles
collections/<name>/<generation>/{header.json, features, index, ids}
plans/<plan>/plan.json, plans/<plan>/document.json
plans/<plan>/runs/<recipe>/<task>
plans/<plan>/parts/<archive>/<task>
plans/<plan>/done/<task>                      written last, by the runner
archives/<plan>/{terrain, bathymetry, world}.pmtiles
```

Publishing stays a separate step: the archive is copied to the key the tiles Worker reads,
as `scripts/upload.sh` does now.

**Runners.** `arpentry-basemap build <plan> --jobs 8` runs a plan on this machine, over a
directory or over R2; it is what the check of §12 runs. A runner across machines needs to
do no more: start a task once its inputs exist, retry one that fails, and stop what depends
on one that fails twice. Since every output is an object and a task's completion is an
object written last, the bucket is the whole of a runner's state. A runner that crashes
resumes by reading it.

## 11. What stays on one machine

| Task | Why it is one | What it holds |
| --- | --- | --- |
| OSM import | a way needs its nodes' locations, which a file sorted by type and id gives in no spatial order; spreading that is a shuffle of every node through the bucket, slower and dearer than one disk | the PBF, about 160 GB of node locations, about 180 GB of collections (extrapolated) |
| water polygons import | small | 0.3 GB, the same for the planet as for Switzerland: the file covers the world |
| link, per `group` level | a component can span any number of shards | about 24 bytes a member |
| assembling a collection | one file | a cursor per run |
| assembling an archive | one file | the table of contents; the archive, unless it streams (§14) |
| a `whole` recipe | it says it needs everything | every input |

The import keeps three or four cores busy on Switzerland (99 s of CPU in 29 s), because it
decodes blocks on every core and hands what they give to one thread in file order
(`crates/arpentry-import/src/osm.rs:5`). At 150 times, that is one to two hours on a machine
with a fast local disk of about a terabyte. It runs once per refresh of the data, and the
change sets of pipeline.md §13 are the way to avoid running it again, not a cluster.

## 12. The identity check

On Switzerland, with the same PBF, water polygons and elevation in both builds:

1. **Local.** `arpentry-relief` for the terrain and the sea floor, then `import`, `derive`
   and `export`, as §1 lists them, into `local.pmtiles`.
2. **Distributed.** `plan` over a directory bucket, with cells at zoom 9 and shards of about
   a hundred thousand features, then `build --jobs 8`. The runner starts tasks in a shuffled
   order, runs a share of them twice, and kills one halfway and runs it again.
3. **Compare.** `cmp` the two archives, each build's two relief archives, and every
   collection's `features`, `index` and `ids`.
4. **Again**, with cells at zooms 7 and 11 and other shard sizes. The archive must not
   change.

`scripts/identity.sh` will run it, before a world build and after any change to the pipeline.
CI does not download half a gigabyte on every push, so a test in `cargo test` will check the
same property on synthetic collections split over a few cells and shards.

## 13. Order of work

Each step ends with a check that needs nothing from later steps. Every step also leaves the
local commands writing the same bytes as before it, checked against the collections and
the archive the commands wrote before the step began.

1. **Measure the world.** Done in part by the build on one machine (`docs/planet-next.md`),
   which gives the totals and not the cost of a cell. Trace a flat region and a rugged one
   beyond the Alps, render the cells of a dense city and of an empty desert, and import and derive a larger country.
   Replace the extrapolations of §2, and decide the cell zoom.
2. **Runs.** `finish_run` and `assemble` for collections, with `finish` going through them.
   - The Swiss collections are unchanged.
   - A collection assembled from runs of a shuffled split equals the one from one run.
3. **Parts.** The layout taken out of `Writer`; `PartWriter`; `assemble`; `--top` and
   `--cell` for `export` and `arpentry-relief`; and an `assemble` command.
   - The Swiss archive assembled from cells at zooms 7, 9 and 11 equals `local.pmtiles`.
   - So does the terrain archive.
4. **Extracts and the bucket.** `Bucket`, `Directory`, `Object`; extracts of collections and
   of archives.
   - Step 3 again, each cell rendered alone from extracts in its own directory.
5. **`group`.** The shape, its local execution, and the chains moved to it.
   - Every chain level of Switzerland is unchanged, byte for byte.
   - The derive's peak memory falls.
6. **Plan, tasks and the local runner.**
   - §12 in full.
7. **R2 and a runner across machines.**
   - §12 with R2 as the bucket; then a continent; then the world.

## 14. Open questions

- **The runner across machines.** Cloudflare Containers fed by a queue, or spot machines
  pulling tasks. The kinds of machine differ: the import wants a large disk, a link wants
  memory, cells want cores. Nothing above depends on the choice.
- **Giant components.** `merge.rs` already notes, at `CHUNK`, that "a patchwork that reaches across a
  country is one component". At zoom 12 the reach is about 100 m (1.1 px of 19 m, times the
  mitre limit of 5), and across the planet's farmland one component may hold millions of
  members, more than one task should hold. The link step counts components before any
  merge runs, so this is cheap to measure on a continent. If it bites, a large component is
  already united as a tree of Hilbert-sorted chunks with a fixed pairing (`merge_component`),
  and the lower nodes of that tree can be tasks of their own without changing the union.
- **A distributed import**, if one machine's import becomes the long pole: blocks decode
  independently, and joining node locations to ways is a shuffle by node id and then by way
  id. Identity holds if the same features come out, since storage order depends only on the
  features.
- **Streaming assembly.** Read the parts by range and write the archive into a multipart
  upload, so that the assembling machine needs no disk. R2 takes 10,000 parts; at the 64 MiB
  `upload.sh` uses, that is 640 GB.
- **Identity across platforms.** If an archive built on a Mac must equal one built on Linux,
  the transcendental functions move to a crate that computes them in Rust (`libm`), and
  zlib-rs's output across CPU features has to be checked.
- **Reusing work across builds.** A generation is new for every collection written, so a
  rebuild that reproduces a collection exactly still makes everything after it stale. A
  digest of a collection's content in its header would let it keep what was built from it.
