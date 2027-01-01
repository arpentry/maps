# Serving zooms 15 to 20

An investigation, with propositions. It asks how the tiles a map draws past zoom 14 should
be made and served, given that `export` cannot precompute them, and it proposes a format
and a deployment. It was written before the code, and option D (§3) is what was built, in
part. Where a number is measured it says so, and where it is extrapolated it says so too.

**What is built.**

- `crates/arpentry-worker`, deployed as `apps/tiles`, answers every tile URL from one archive
  on R2. `AsyncArchive` in `arpentry-pipeline` passes the archive's zooms through as stored
  and cuts the deeper ones, down to the Worker's `MAX_ZOOM` of 20, out of the deepest. The
  deepest is passed through too, so a browser at zoom 14 does receive the source tile.
- `export` writes its deepest zoom at an extent of 262,144. With `--maxzoom 14 --mode custom`,
  which is what §5 calls `--source-zoom 14`, that zoom also carries what the document draws
  down to its own `maxzoom`, 16.
- A whole answer is kept at the edge, and an isolate keeps the sixteen source tiles it decoded
  last. The bytes of source tiles are not cached apart.

Not built: the zoom range on each feature and the render step that would filter by it
(`FeatureSource`, `source_plan`), `serve --archive`, and the display grid of 8192: display
tiles are 4096 units across. A cut tile carries what its source tile holds in that place,
and the style's own zooms decide what is drawn of it.

## 1. The problem

Zoom `z` has `4^z` tiles. A static archive pays for every tile that holds something, and
past zoom 14 the tiles that hold something are most of the land.

| Zoom | Tiles in the world | Metres per tile unit (4096 units) | Metres per pixel (512 px) |
| --- | --- | --- | --- |
| 14 | 268 M | 0.60 | 4.8 |
| 15 | 1.07 G | 0.30 | 2.4 |
| 16 | 4.3 G | 0.15 | 1.2 |
| 18 | 69 G | 0.037 | 0.30 |
| 20 | 1.1 T | 0.0093 | 0.075 |

Measured on the Swiss extract (2020, 347 MB, bbox 5.9,45.8,10.5,47.9), release build,
10 cores, 2026-09-15:

| Export | Tiles | Bytes | Time |
| --- | --- | --- | --- |
| zoom 12 alone | 1,908 | 112 MB | 1.4 s |
| zoom 13 alone | 7,350 | 203 MB | 8.8 s |
| zoom 14 alone | 29,400 | 290 MB | 13 s |
| zooms 0 to 16 | 626 k | 1.58 GB | 5 min before the rectangle clipper, under a minute since |

Tile counts quadruple per level and bytes roughly double, because a tile's fixed cost --
layer names, keys, the gzip frame -- is paid per tile while the geometry is only split. The
planet is about 230 times the Swiss extract by PBF size, so by extrapolation a planet
archive is roughly 150 GB to zoom 14 and 350 GB to zoom 16, and beyond that multiplies by
four per level without bound. Zoom 16 is the last level that a static archive can carry,
and it is already expensive to store, copy and rebuild.

The client cannot fill the gap by stretching zoom 14 tiles either, which is what a MapLibre
source with `maxzoom: 14` does:

- **Precision.** MapLibre rescales every feature it loads onto its own grid of 8192 units a
  tile and rounds, so a tile keeps a sixteenth of a pixel at its own zoom whatever extent
  it was encoded with. At zoom 14 that is 0.30 m, a 4 px step at zoom 20, and every building
  is a staircase. A tile encoded with a finer extent (§3.D) does not help the client; only a
  server that cuts the deeper tiles from it can use the precision.
- **Content.** A feature the document admits only from zoom 15 or 16 -- house numbers, small
  points of interest, service roads, details the style hides at 14 -- is not in the zoom 14
  tile and can never appear.
- **Weight.** A city tile at zoom 14 carries everything the deeper zooms would show: Zürich's
  centre is 222 KB gzipped at zoom 14 and 291 KB at zoom 13 (measured), against 37 KB at
  zoom 16 and 3.5 KB at zoom 18.

So zooms 1 to 14 belong in an archive, and zooms 15 to 20 have to be computed when they are
asked for. The question is from what, and where.

## 2. What the pipeline already gives

Three properties of `docs/pipeline.md` make the high zooms cheap to compute:

1. **Pull and push are one function.** A served tile and an exported tile are the same
   bytes. Nothing new has to be written to render a tile on request; `serve` does it.
2. **Rendering is per feature.** A tile costs the features that meet its buffered area, each
   filtered, projected, clipped and encoded on its own. Every operation that looks at more
   than one feature is a recipe and was done at `derive`. At zoom 15 and beyond, the
   document reads the imported and derived collections directly -- the chains stop at 12 --
   through filters, so there is nothing left to precompute per zoom.
3. **A tile is cheaper the deeper it is.** Fewer features meet a smaller area.

Measured with `serve` over the Swiss collections, a copy of the document with
`source.maxzoom` raised to 20, one request at a time, median of six warm requests:

| Spot | z13 | z14 | z15 | z16 | z17 | z18 | z20 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Zürich centre | 45 ms / 291 KB | 34 ms / 222 KB | 13 ms / 86 KB | 10 ms / 37 KB | 2.9 ms / 10 KB | 1.2 ms / 3.5 KB | 0.3 ms / 72 B |
| Lausanne centre | 23 ms / 145 KB | 24 ms / 152 KB | 8.6 ms / 58 KB | 8.1 ms / 34 KB | 3.4 ms / 13 KB | 1.2 ms / 3.8 KB | 0.3 ms / 72 B |
| Jura forest | 3.7 ms | 1.7 ms | 1.3 ms | 0.9 ms | 0.8 ms | 0.8 ms | 0.4 ms |
| Middle of Lake Geneva | 0.9 ms | 0.8 ms | 0.8 ms | 0.9 ms | 0.8 ms | 0.8 ms | 0.3 ms |

Sizes are gzipped. The lake is the case that was feared -- a large polygon decoded whole for
a tile deep inside it -- and it costs under a millisecond, because the tile clipper is a pass
over the vertices. The ocean at zoom 20 is 0.3 ms. So one core renders on the order of a
hundred zoom 15 city tiles a second and a thousand at zoom 18. Compute is not the constraint.
The constraint is **where the collections are**: `Collection` maps files, and a renderer
needs the data on a disk it can map.

## 3. Options

### A. Precompute deeper

Push the static archive to zoom 15 or 16 and let MapLibre stretch the rest. By the
extrapolation above, the planet to zoom 16 is a few hundred gigabytes and a few hours of
export on ten cores. It is feasible, and it is the simplest thing that improves on today,
but it settles the precision question at 2 px at zoom 20, admits no content past 16, and
makes the archive a heavy thing to rebuild and to copy. Keep the split point as a knob --
`export --maxzoom` already is one -- and decide it by cost against the options below.

### B. Virtual machines with the collections on local disk

Run `serve` as it is on a few machines, each holding a copy of the data directory, behind a
CDN. The Swiss data directory is 2.3 GB (of which the water polygons are 0.64 GB, twice,
and are the same size for the planet); the planet would be a few hundred gigabytes, which
fits a block volume. Collections are immutable and generation-named, so shipping them is a
sync of new directories and a swap of links, and the server's `--watch` already reopens.

What `serve` lacks for this: cache headers (it sends `no-store`, on purpose, for a map being
made), an in-process tile cache, a health route, CORS, and a version in the URL or an
`ETag` so a CDN can hold a tile until the data changes. All of it is small.

What this does not solve: every machine needs the whole data directory, so a region cannot
be served from a function or a small node, and scaling out means copying hundreds of
gigabytes per node. It is the right first production step, and the wrong final shape.

### C. Functions reading the collections from a bucket by range requests

The collection format is nearly cloud-native already: it is FlatGeobuf's shape, a packed
Hilbert R-tree over fixed-size entries in front of records in the same order, and
`arpentry-io` has `AsyncReadAt` over HTTP. A tile could be answered from a bucket without a
disk. Count the reads, though:

- The tree is 16-way and seven levels deep at a hundred million entries. A descent is one
  read per level, so about seven sequential round trips per collection per tile, unless the
  upper levels are held in memory. The levels above the leaves are a sixteenth of the leaf
  level; the leaf level itself is 20 bytes per feature -- 57 MB for Switzerland's
  `osm.areas`, some 13 GB for the planet's -- and cannot be held in a function.
- Then the offsets table and the records, one or a few reads each thanks to the Hilbert
  order.
- A zoom 15 tile reads about fifteen collections.

That is on the order of a hundred range requests per tile, many of them sequential. At 20
to 50 ms each from a bucket it is seconds per tile, and the request charges add up. The
format is right for a bbox query over one collection and wrong for a tile over many. The
lesson is the one PMTiles teaches: what a tile needs should be **one addressed blob**.

### D. One archive, and a worker between it and the browser

Precompute the pyramid to zoom 14 once more, in one archive, but let zoom 14 be different
from the levels above it: zooms 1 to 13 are **display tiles** as `export` writes them today,
and zoom 14 is a **source tile** that carries everything zooms 14 to 20 need, at a finer
grid. Every request goes through a worker that sits between the archive and the browser.
It passes a display tile through as stored and cuts every tile from zoom 14 down out of
the source tile above it. The browser sees ordinary vector tiles at every zoom.

```text
                    ┌──────────────────────────── archive.pmtiles on R2 ──────────────────────┐
  collections ──▶ export ──▶ z1–13 display tiles, 8192 grid    ──▶ worker: pass through ──▶ CDN ──▶ browser
                        └──▶ z14 source tiles, 262144 grid    ──▶ worker: render z14–20 ──┘
```

A source tile differs from a display tile in four ways, and the first three are what the
document's demand analysis already knows how to state per zoom:

1. **Precision.** The MVT extent is a parameter of each layer, not a constant of the format.
   At zoom 14, an extent of 262,144 units (8192 × 2^5) puts a unit at 9.3 mm -- the
   collections' own grid -- so a zoom 20 tile cut from it is as exact as one rendered from
   the collections: a source unit is 9.3 mm and a unit of the 8192 grid at zoom 20 is 4.7 mm,
   so the cut is within two client units of the truth. Measured by exporting zoom 14 of
   Switzerland with that extent through the existing encoder: 397 MB against 290 MB (+37%),
   Zürich's centre tile 347 KB against 222 KB (+56%); about a byte more per coordinate.
2. **Content.** Every feature any query admits at a zoom from 14 to 20, with its zoom range
   carried as a tag so the worker can gate it per zoom. Nothing is simplified.
3. **Attributes.** The union of what the style reads at zooms 14 to 20, plus what the
   filters read, internal tags included; a display tile carries only its own zoom's.
4. **Buffer.** The ordinary tile buffer, a sixteenth of the width, which covers the buffered
   area of every tile below it.

The browser never sees a source tile: zoom 14 itself is rendered from it like zoom 15, so a
zoom 14 viewer downloads a zoom 14 display tile and not the precision and content of the
zooms below. That is why one archive is enough.

Why this is better than a pack format of its own: no new codec, since the tile encoder and
the borrowing decoder exist; no split into deeper packs, since the zoom 14 grid is already
fine enough that a city source tile is a few hundred kilobytes; a container that go-pmtiles
and `pmtiles show` can open for inspection; and `export` writes it, with the document told
what to select at the source zoom.

**Grids.** One grid throughout: the display tiles are encoded at 8192, the worker's output
is 8192 at every zoom it renders, and the source extent is 8192 × 32. That is the grid
MapLibre rescales every tile onto (§1), so nothing the client can hold is lost, and a source
unit is exactly a thirty-second of a display unit. The cost is measured in §7. The relief
is already in every exported tile, since `export` concatenates the terrain and bathymetry
layers, so the source tile carries it at the source grid and the worker cuts it with
everything else. Nothing else needs to be stored.

**Sizing.** A source tile holds each feature once, clipped to its buffered area, so the
archive is bounded by the collections the high zooms read plus the border duplication, not
by the tiles below it. Switzerland's zoom 14 display export is 290 MB; the source tiles are
that plus precision plus the content and attributes of zooms 15 to 20, to be measured, and
in any case far under the 1.58 GB of tiles to zoom 16 alone. For the planet, a few hundred
gigabytes in one file on a bucket, where a display archive to zoom 20 does not exist at any
size. Zoom 14 has 268 M tiles, of which land is about a third; a PMTiles directory over
that many entries is what planet archives already carry.

**The renderer.** It is the relief's `Overzoom` made into a renderer. `Overzoom` already
finds the ancestor above a tile, keeps the last sixteen decoded, cuts the child's window out
with the tile clipper and magnifies it, and answers "this polygon covers the window whole"
from a grid without touching a vertex. What it does not do is what `Renderer::draw` does
per feature: filter by the query, gate by zoom range, keep the attributes of the zoom,
simplify by the query's tolerance. So the renderer is `draw` run over the features of a
decoded source tile instead of the features of a collection -- one seam, a source of
features, with two implementations (§5). Everything after the seam is unchanged, so a tile
has the same bytes from collections, from a source tile or from a display archive: invariant
4 of the pipeline, one step further.

## 4. Proposition

The archive lives on Cloudflare R2. A Cloudflare Worker answers every tile URL from it. The
same renderer also runs as `serve` on a machine, for making the map and for anyone not on
Cloudflare; the worker is the production shape.

**The worker** is the Rust renderer compiled to wasm: the PMTiles async reader over a
positioned reader implemented on the R2 binding's range gets, the tile decoder, the
per-feature draw step, the tile encoder and gzip. Per request:

1. Parse `/{generation}/{z}/{x}/{y}.mvt`. The generation is the archive's; a URL with
   another one is not found.
2. Zooms 1 to 13, above the source zoom: look the tile up, return its bytes as stored,
   gzipped, or the empty tile (§7) where the archive holds nothing. This is what Protomaps'
   worker over R2 already does, and its directory handling is the model.
3. Zoom 14 and below: find the source tile above, decode it or take it from the cache,
   render the requested tile at the 8192 grid, gzip, return.

**Three caches**, outermost first:

- The response at the edge, `Cache-Control: public, max-age=<long>, immutable`, keyed by the
  URL. The generation in the path is what makes it safe: publishing a new archive changes
  every URL, and nothing is purged or served stale.
- The bytes of each source tile in the Cache API, keyed by generation and coordinate, so a
  viewer's neighbouring zoom 18 requests, which land on the same source tile, do not each
  read R2. The archive's leaf directories go in the same cache, or each miss pays two more
  range reads.
- The decoded source tiles in isolate memory, sixteen or so as the relief overzoom keeps,
  so the decode is paid once per neighbourhood.

A miss then costs one R2 range read plus a decode plus the milliseconds of §2. R2 to a
worker carries no egress charge, and a planet-sized archive is a few dollars a month to hold.

**Limits to design within.** A Worker isolate has 128 MB of memory, wasm allocations
included; a request on the paid plan has 30 s of CPU by default (10 ms on the free plan, so
the paid plan is required); a Worker is at most 10 MB compressed on the paid plan. A decoded
city source tile is a few megabytes and a zoom 15 render was 13 ms native, so expect tens of
milliseconds in wasm, to be measured before the cache is sized. The renderer without
`rayon`, memory mapping or `reqwest` should fit the size limit with room. The internal-tag
rule -- a tag starting with `_` is never written into a tile -- is lifted by the source
export for the zoom range and for any internal tag a filter reads, and the worker applies
it again when it renders.

Compared with the alternatives: A alone stops at 16 with visible steps; B binds every
renderer to a copy of the whole data directory; C spends a hundred reads where D spends one.
D is more code than B, but the code is a rearrangement of what exists: the tile codec, the
PMTiles reader and writer, the export loop, the overzoom cache and grid, the render step.

## 5. Interfaces

Sketches that fix the shape; names may move.

```rust
/// What a query reads at render time: a collection on disk, or the source tile above the
/// tile being drawn.
pub trait FeatureSource: Send + Sync {
    /// Every feature whose envelope meets `area` and whose zooms meet `zooms`.
    fn select(&self, area: Rect, zooms: Zooms) -> impl Iterator<Item = Selected<'_>>;
}

/// An archive opened over a positioned reader, with a cache of decoded source tiles.
pub struct Tiles<R: AsyncReadAt> { reader: arpentry_pmtiles::AsyncReader<R>, recent: /* LRU */ }

impl<R: AsyncReadAt> Tiles<R> {
    pub async fn open(source: R) -> Result<Self, TilesError>;
    /// A display tile as stored, for a zoom above the source zoom.
    pub async fn stored(&self, coord: TileCoord) -> Result<Option<Bytes>, TilesError>;
    /// The source tile above a coordinate, decoded, or `None` where the archive holds nothing.
    async fn above(&self, coord: TileCoord) -> Result<Option<Arc<Decoded>>, TilesError>;
}

/// The R2 binding as a positioned reader: one range get per read.
impl AsyncReadAt for R2Object { /* in the worker crate */ }

/// What `export` selects at the source zoom: the union over zooms 14 to 20 of each
/// query's features and attributes, worked out from the document as the per-zoom demand
/// is today.
pub fn source_plan(spec: &MapSpec, zoom: u8) -> Tileset;
```

`Selected` is the one shape `draw` reads -- identifier, zoom range, tags by key, geometry
in metres -- and both a `FeatureRef` from a collection and a feature decoded from a source
tile (its coordinates moved back from tile units to metres, its zoom range read from the
tag that carries it) present it. The renderer's `QueryPlan` holds a `FeatureSource` instead
of a `Collection`. `Renderer::open` builds one over the data directory as today;
`Renderer::over_source` builds one whose queries all read the source tile above the tile
being drawn. `Map` composes either with the relief, as now.

Command line and crates:

| Command | Reads | Writes |
| --- | --- | --- |
| `export <map> <data> <archive> --source-zoom 14` | the collections; display tiles below the source zoom, source tiles at it, with `--extent` 262144 for the source | one archive |
| `serve <map> --archive <path or url>` | the archive | tiles over HTTP, every zoom through the renderer, with cache headers and the generation in the path |
| `export`, `serve <map> <data>` | as today | as today |

`arpentry-worker` is a new crate: the Cloudflare entry point, the R2 reader, the Cache API
layer, and nothing else -- the renderer stays in `arpentry-pipeline`, which must build for
`wasm32` without its `rayon`, mapping and file features.

## 6. Order of work

Each step is useful on its own and checked without the ones after it. The first two are
done, and the third in part.

1. **The archive read by awaiting, and the Worker.** Done 2026-09-15: `AsyncArchive` in
   `arpentry-pipeline` answers an archive's zooms as stored and cuts the deeper ones from its
   deepest, over any positioned reader; `crates/arpentry-worker` is the Cloudflare entry
   point over R2, with the generation in every URL, the edge cache, and `/tiles.json` as
   the way in. Over an archive exported to zoom 14 as it is today it already serves zoom
   20, with zoom 14's content and precision stretched: what a browser would do, done where
   the precision can later be kept.
2. **The source extent.** Done 2026-09-16: `export` writes its deepest zoom at the source
   extent (§3.D) -- the display extent and six doublings, one for each zoom the worker cuts
   below it -- so the cut tiles keep the collections' precision. Written at the display
   extent instead, zoom 14's units land four screen pixels apart at zoom 19 and eight at
   zoom 20, which is what a parking bay is drawn out of; at the source extent they land
   eight to the pixel. Which zoom is the deepest belongs to the export and not to the
   document, because `--maxzoom` stops an archive short of what the document draws, so the
   export says so before the renderer reads the document. Measured over Yverdon, zooms 10
   to 14: 2.46 MB against 1.87 MB, +31.5%, against the +37% §3.D expected for the country.
3. **The source plan and `FeatureSource`.** The zoom 14 tile carries the content and the
   attributes of zooms 14 to 20 with each feature's zoom range as a tag, and the cut becomes
   a render: filter by zoom, project attributes, simplify, then clip and magnify. This is
   the step that turns "zoom 14 stretched" into "zoom 20 drawn". Done in part: `export --mode
   custom` puts the content and the attributes in the tile, down to the document's `maxzoom`.
   The zoom ranges and the render step are not built.
   - Same bytes as a render from the collections, for every tile of a zoom 14 to 20 pyramid
     over a few Swiss zoom 14 tiles, up to a coordinate rounded through tile units.
4. **`serve --archive`.** Not built. The same `AsyncArchive` behind the local server, for making the
   map and for anyone not on Cloudflare. Measure reads per tile over `Http` (expected: one
   per source-tile miss, plus directory reads until they are cached).
5. **Measure the Worker.** The wasm slowdown against §2, cold start, memory, and cost per
   thousand misses, over the Swiss archive.
6. **Changes (§13 of the pipeline).** A source tile is identified by its coordinate, so a
   change set in the collections dirties source tiles the way it dirties partition outputs,
   and the export rebuilds only those. Not before the archive is in use.

## 7. Decisions

The questions the first draft left open, settled on 2026-09-15 by measurement where a
measurement was possible. Byte counts are Swiss exports over the usual bbox, through the
existing encoder with its constants changed and then restored.

**One grid: 8192 everywhere.** Encoding the display tiles at 8192 instead of 4096 costs
4.8% over zooms 0 to 13 (387 MB against 370 MB) and 11% on Zürich's zoom 13 tile (324 KB
against 291 KB). For that, every tile the browser holds keeps a sixteenth of a pixel
instead of an eighth, the display grid, the rendered grid and MapLibre's grid are the same
number, and the source extent is a whole multiple of it. `EXTENT` becomes 8192 and
`BUFFER` 512; tolerances are in pixels and do not move. Not done: they are still 4096 and
256 (`crates/arpentry-maplibre/src/vectortile/mod.rs`).

**Source tiles carry the demanded tags, not all of them.** Keeping every tag costs 18% over
the country at zoom 14 (341 MB against 290 MB), doubles Zürich's zoom 14 tile (439 KB
against 222 KB) and adds 41% to a zoom 16 sample of Zürich (4.1 MB against 2.9 MB over 210
tiles): city features carry many tags the style never reads. The source tile therefore
carries the union over zooms 14 to 20 of what the style reads and what the filters read,
which the demand analysis computes per zoom today. Nothing drawable is lost, because an
attribute the document does not read cannot be drawn; and a document that starts reading
one needs a new export of the display levels anyway, since they carry only their own
attributes.

**The seam is in metres.** A feature decoded from a source tile is moved back to metres --
one multiply and one add per coordinate, exact to the source grid -- and handed to `draw`
unchanged, so collections and source tiles share one code path after the seam, and the
"same bytes" check of §6 step 3 is what proves it. The coverage grid of the relief
overzoom works on any geometry and is built over the source tile's area in metres.
Clipping and magnifying in tile units, as `Overzoom` does, would save the conversion and
cost a second path; it is not worth taking unless a measurement in wasm says the
conversion shows.

**An empty tile is a 200 with an empty body, not a 204.** Cloudflare's edge caches only
200, 206, 301, 302, 303, 404 and 410 by default and never a 204, so a 204 for every empty
tile of open water at zoom 18 would reach the worker each time. A zero-length body is a
valid vector tile with no layers, MapLibre reads it as one, and it is cached at the edge
and in the Cache API like any other tile. The Worker answers so; the local `serve`, which no
edge caches, answers a 204.
The renderer keeps the relief overzoom's coverage grid so that "covered whole" and
"missed" are answered without a vertex being looked at, and identical tiles of open water
are stored once in the archive by its writer as they are today.
