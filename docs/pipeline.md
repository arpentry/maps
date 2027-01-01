# The vector pipeline

This document specifies how vector tiles are made from geographic data: the abstractions,
their contracts, and how they compose. It was written before the code and is kept in step
with it: everything here is built except §13, *Changes*, which is a design. Signatures are
abridged from the code, mostly `crates/arpentry-collection`, `crates/arpentry-import` and
`crates/arpentry-pipeline`, whose documentation has them in full.

## 1. Overview

Tiles are made in three stages. The stages communicate only through files.

```text
  source data ──▶ import ──▶ collections ──▶ derive ──▶ collections ──▶ render ──▶ tiles
                  (once)                    (recipes)                  (per tile)
```

- **Import** turns source data into collections of features.
- **Derive** runs recipes. A recipe reads collections and writes one collection.
- **Render** makes one tile from the collections, as the map document describes. It is
  driven two ways:
  - **pull**: a server renders each tile when it is requested;
  - **push**: an export renders every tile that holds data into an archive.

One rule decides which stage does a piece of work:

> **Work that looks at more than one feature is a recipe. Everything else happens at
> render time.**

At render time each feature is handled on its own: selected by area and zoom, filtered,
simplified, reduced to the attributes the map draws, clipped and encoded. That is cheap
enough to do on request. Merging, joining and generalizing look at many features at once,
so they are done ahead of time and stored. Pull and push therefore run the same render
function over the same stored data.

## 2. Invariants

These hold everywhere, and the rest of the document relies on them.

1. **Collections are immutable.** A collection is written once, appears whole or not at
   all, and never changes. A new result is a new collection that replaces the old one.
2. **Recipes are deterministic.** The same input collections always give the same output
   collection, feature for feature and in the same order.
3. **Rendering is per feature.** A tile depends only on the features that meet its area,
   each considered on its own.
4. **One tile, one answer.** Render the same tile from the same collections and map, and
   you get the same bytes, whether it was served or exported.
5. **Errors are found when things are opened, not while they are used.** Anything a map
   or recipe set gets wrong is reported when it is loaded. After that, rendering a tile or
   running a recipe can fail only because reading or writing a file failed.

## 3. Terms and units

| Term | Meaning |
| --- | --- |
| **Coordinates** | Web Mercator, in metres. Longitude and latitude appear only at the edges of the system: in importers, in a header's `bounds` and in `cat`. |
| **Zoom** | An integer `z` from 0: a map document draws to 20 unless it says otherwise. At zoom `z` the world is `2^z × 2^z` tiles. |
| **Pixel** | A tile is 512 pixels wide. One pixel at zoom `z` is `W / (512 · 2^z)` metres, where `W = 40 075 016.686` m is the width of the world. Every tolerance, distance and threshold that depends on scale is given in pixels. |
| **Zoom range** | Half-open, `[min, end)`: it holds `z` when `min ≤ z < end`. The same convention is used for features, queries and layers. |
| **Envelope** | The smallest axis-aligned rectangle containing a geometry. |
| **Tile area** | The square a tile covers. Point ownership uses half-open edges: the minimum edges are inside the tile, the maximum edges are outside. |
| **Buffered tile area** | A tile area grown by a margin on every side. |

## 4. Feature

A feature is one geographic object.

```rust
pub struct Feature {
    pub zooms: Zooms,           // where it may be drawn; all zooms by default
    pub tags: Tags,             // key → Value
    pub geometry: Geometry<f64> // point, line, polygon, or multi-*, in metres
}

pub enum Value { String(String), Integer(i64), Float(f64), Bool(bool) }
```

A `Feature` has no identifier. Identifiers are given when a feature is stored in a
collection, by whoever stores it. A stored feature is read back as a `FeatureRef`, which
has the same content plus `id() -> u64`. Keeping the identifier out of the content means
a recipe cannot produce duplicate identifiers: the rules in §6 assign them.

Values are the scalar types a vector tile can carry. A tag key that starts with an
underscore is internal: recipes and filters can read it, and rendering never writes it into
a tile.

## 5. Collection

A **collection** is a set of stored features that can be read by area. It is a directory in
a **data directory**, and its name is the directory name (`[a-z0-9_.]+`, not starting with a
dot, for example `osm.areas` or `landuse.z9`).

```rust
impl Collection {
    pub fn open(dir: &Path) -> Result<Self, CollectionError>;

    /// Every feature whose envelope meets `area` and whose zoom range meets `zooms`.
    /// Exact on envelopes, not on geometries: a feature whose envelope meets the area
    /// but whose shape does not can still be returned. Callers clip.
    pub fn query(&self, area: Rect, zooms: Zooms) -> impl Iterator<Item = FeatureRef<'_>>;

    /// Every feature, in storage order. `par_iter` does the same across threads.
    pub fn iter(&self) -> impl Iterator<Item = FeatureRef<'_>>;

    /// The feature with this identifier.
    pub fn get(&self, id: u64) -> Option<FeatureRef<'_>>;

    pub fn header(&self) -> &Header;
}

impl CollectionWriter {
    pub fn create(dir: &Path) -> Result<Self, CollectionError>;
    /// Features can be added in any order.
    pub fn add(&mut self, id: u64, feature: &Feature) -> io::Result<()>;
    /// Sorts, indexes and publishes the collection. Refuses a duplicate identifier.
    pub fn finish(self, provenance: Option<Provenance>) -> Result<Collection, CollectionError>;
}
```

The collection guarantees:

- Identifiers are unique within it.
- Storage order is fixed. It is a secret of the format, and deterministic: two
  collections with the same features iterate in the same order. That order places features
  that are close in space close on disk, and `query` relies on it.
- The writer builds the collection under a temporary name and renames it into place, so
  readers see either the old collection or the new one, never a partial one. On Unix the
  collection's name is a symbolic link to the directory of its generation, and what is
  renamed is the link (`crates/arpentry-collection/src/publish.rs`).
- `FeatureRef` borrows from the stored bytes. Reading tags copies nothing, and the geometry
  is decoded only when asked for.

### The header

`header.json` is plain text:

```json
{
  "name": "landuse.z9",
  "count": 412803,
  "bounds": [5.95, 45.81, 10.49, 47.81],
  "zooms": [9, 10],
  "keys": ["landuse"],
  "geometry": ["MultiPolygon", "Polygon"],
  "generation": "3f9c0a2e5b714d18",
  "provenance": {
    "recipe": "landuse.z9",
    "version": "a41c7e02",
    "inputs": { "landuse.z10": "77d2e91c04ab3f65" }
  }
}
```

The `bounds` are in degrees, for people reading the header. The **generation** is
different for every collection ever written, even two with identical content. The
**provenance** records what wrote the collection and which generation of each input it
read. It is absent for imported collections.

### On disk

| File | Contents |
| --- | --- |
| `features` | Records in storage order. Each record holds the identifier, the zoom range, the tags (keys as indices into the header's `keys`, values inline) and the geometry. Coordinates are fixed-point: a 32-bit integer across the width of the world, about one centimetre. Each ring or line is stored as zigzag-varint deltas. |
| `index` | A packed spatial index over the records' envelopes. Each entry also holds the zoom range, so `query` skips features outside the zooms without decoding them. Built once, read in place. |
| `ids` | Sorted identifiers, each with the position of its record. |
| `header.json` | As above. |

Only keys are interned. A collection has a few thousand keys and up to hundreds of millions
of distinct values.

## 6. Identifiers

Every stored feature has a 64-bit identifier. Whoever stores the feature decides it:

| Stored by | Identifier |
| --- | --- |
| OSM import | The element's id shifted left by two, with its kind in the two low bits: node 0, way 1, relation 2. Identifiers are therefore unique across all three imported collections. |
| Any other importer | The identifier the format gives the feature, when it is a non-negative integer. Otherwise the feature's position in the file. |
| `map` or `join` recipe | The identifier of the input feature it came from. |
| `partition` recipe | The id of the partition's tile shifted left by 24, plus the feature's position in the recipe's output. A partition that returns more than 2^24 features is an error. |
| `whole` recipe | The feature's position in the recipe's output. |

Because of these rules, a derived feature can be traced to its origin: an input feature for
`map` and `join`, a tile for `partition`. §12 depends on that.

## 7. Getting data in and out

Data enters the system one way: an **importer** reads a file in some format and writes
collections through `CollectionWriter`. Each format has its own importer. Importers share
nothing but the writer, so adding a format changes nothing else.

```rust
pub fn import_osm(source: impl ReadAt, data: &Path) -> Result<ImportSummary, ImportError>;
pub fn import_shapefile(reader: Reader<impl ReadAt>, name: &str, data: &Path) -> Result<ImportSummary, ImportError>;
pub fn import_geoparquet(reader: Reader, name: &str, data: &Path) -> Result<ImportSummary, ImportError>;
pub fn import_overture(files: &[PathBuf], data: &Path) -> Result<ImportSummary, ImportError>;
pub fn import_text(input: impl BufRead, name: &str, data: &Path) -> Result<ImportSummary, ImportError>;
pub fn import_geotiff(files: &[PathBuf], level: f64, name: &str, data: &Path) -> Result<ImportSummary, ImportError>;
```

A raster enters as areas: `import_geotiff` traces the ground where the raster reaches a
level, across the files a mosaic is cut into, with a smooth outline rather than the edges of
the pixels. A canopy height map read at 3 m becomes the ground under the trees.

**A binary format is read natively.** Data is never converted to text on the way in.
Supporting a new binary format means two pieces:

- a reader for it, plus a writer if collections ever need to be written back out in that
  format. These live in a crate of their own that knows nothing about collections.
- a short importer that connects that reader to `CollectionWriter`.

The OSM reader is the first such format. The shapefile reader is the second, since
coastline polygons are distributed as shapefiles: `arpentry-shapefile` decodes the
geometries of the `.shp` file and the attributes of the `.dbf` table, and the importer
projects the geometries from what the `.prj` sidecar declares -- degrees, or Web Mercator
metres kept as they are -- and stores each record under its number, with its attributes as
tags. What is done with the features is the map's business: the basemap tags the water
polygons as the ocean in a recipe, not in the import.

GeoParquet is the third, read by `arpentry-geoparquet`: `import_geoparquet` stores one file as
one collection, and `import_overture` the themes Overture Maps publishes, as
`overture.points`, `overture.lines` and `overture.areas`. GeoTIFF is read by `arpentry-dem`.

### OSM import

`import_osm` writes three collections:

| Collection | Holds |
| --- | --- |
| `osm.points` | Nodes with at least one tag. |
| `osm.lines` | Ways that are not areas. |
| `osm.areas` | Closed ways that are areas, and relations of type `multipolygon` or `boundary`, with their rings assembled. |

A closed way is an area unless it carries `highway`, `railway` or `barrier`, or it is a
member of an administrative boundary and carries none of the subject keys below: the ring of
an enclave, whose relation is the area. `area=yes` and `area=no` decide before either rule. A
relation tagged `natural=coastline` is not assembled. That policy is written in one place in
the import (`is_area` in `crates/arpentry-import/src/osm.rs`), and is expected to be refined
there.

The import reads the file in four passes, and needs it sorted by type and id, as extracts and
planets are:

1. **Relations.** For every way that is a member of a multipolygon relation, record which
   of the **subject keys** the relation carries. The subject keys are a fixed list in the
   import (`landuse`, `leisure`, `natural`, `amenity`, `building`, …). For every way that
   is a member of a `boundary=administrative` relation of type `boundary` or
   `multipolygon`, record the relation's `admin_level`.
2. **Nodes.** Their locations are held in a map keyed by node id, backed by a mapped file so
   it can be larger than memory. Those with tags are `osm.points`.
3. **Ways.** Each becomes a line or an area. It gets a boolean tag
   `_covered:<key>` for every recorded key, and an integer tag `_boundary:admin_level`, the
   lowest recorded level, when it has one. A way with no tags of its own is left out, being
   a relation's geometry, unless it has a level.
4. **Relations** again, now that their ways are known: the rings of the area relations are
   assembled.

That tag turns "a landuse way that is not already part of a landuse multipolygon" into a
test on the feature alone:

```json
["all", ["has", "landuse"], ["!", ["has", "_covered:landuse"]]]
```

The level does the same for a border. Countries, states and districts are relations, and
the ways they list need not say what they divide: the border between the United States and
Canada along the 49th parallel is ways tagged with a name and a source. With the level on
the way, every stretch of border is one line, drawn once at the lowest level among the
boundaries that hold it. Lines cut from the assembled boundaries in `osm.areas` would draw
each shared border once per area on either side and once more per level, a duplicate to be
found again by comparing geometry; they would lose a border wherever a relation's rings do
not close; and they would lose the way's own tags.

Some elements cannot be assembled: a ring that does not close, or a way that references a
missing node. These are left out and counted in the summary. They are not errors. The
import fails only when it cannot read or write.

### The text form

A collection also has a text form: GeoJSON features, one per line, in longitude and
latitude. Each line carries the feature's identifier and zoom range as extra members. The
text form is for three things only:

- **Small inputs.** `import` reads it for data that no binary reader handles yet. Scalar
  properties become tags; nested ones are dropped and counted.
- **Inspection.** `cat` writes a collection in this form, or only the part of it that
  meets `--bbox` and `--zoom`.
- **Tests.** Importing what `cat` wrote gives back the same features.

The text form is never used between stages, and never for bulk data. Every coordinate would
be written out as decimal text and parsed back, which takes several times the space and far
more time than reading the binary records.

## 8. Recipes

A **recipe** turns one or more input collections into exactly one output collection. The
output has the recipe's name.

Every recipe has:

- a **name**, which is also the name of its output;
- its **inputs**, by name;
- a **version**, a string that changes whenever what the recipe computes changes;
- a **function**, which must be deterministic and must read nothing but what the engine
  gives it.

There are four shapes. They differ in how much the function sees.

### `map`: one feature at a time

```rust
recipes.map(name, input, version, |f: &FeatureRef| -> Option<Feature> { … });
```

The function runs once for every feature of the one input. Each `Some` becomes an output
feature with the input feature's identifier. Use it for filters, computed attributes, label
points and zoom ranges.

A map recipe has exactly one input. To combine collections, a layer lists several queries
(§10); a recipe does not union them.

### `join`: one feature at a time, with lookups nearby

```rust
recipes.join(name, input, probes, reach, version,
             |f: &FeatureRef, probes: &Probes| -> Option<Feature> { … });
```

This works like `map`, but the function can also query the collections named in `probes`.
Every query is limited to the input feature's envelope grown by `reach`, in metres: the
engine clips the query area to that rectangle. Querying a collection that is not in
`probes` is a programming error, and panics.

`probes.query(name, area)` finds features by envelope, and the function tests their shapes.
`probes.containing(name, point, keep)` runs the commonest such test itself: it finds the
features `keep` accepts whose shape holds the point, as `geo`'s `Contains` decides: a point on
an edge is held by neither of the areas the edge divides. It gives the same answer for less. A shape is decoded once for the neighbouring
features that ask about it, and a large area's edges are indexed, so a country's outline
is not walked round for every street inside it. Measured on 2026-11-14, this took the
gazetteer's recipes over Switzerland from 481 core-seconds to 39.

The reach limit makes a join's dependencies exact. A feature's output can change only when
something within its reach changes, and §12 relies on that.

### `partition`: one tile at a time

```rust
recipes.partition(name, inputs, Partition { zoom, buffer }, version,
                  |batch: Batch| -> Vec<Feature> { … });

pub struct Batch { pub tile: TileCoord, pub area: Rect /* buffered */, /* inputs */ }
impl Batch { pub fn take(&mut self, input: &str) -> Vec<Feature>; }
```

For every tile `T` at the partition zoom whose buffered area meets at least one input
feature:

1. **Gather.** From each input, collect every feature whose envelope meets `T`'s area grown
   by `buffer` pixels, in storage order and at every zoom.
2. **Run.** Call the function once with that batch.
3. **Clip.** Clip each returned feature to `T`'s area, without the buffer. Features that
   come out empty are dropped. Points outside `T` are dropped, so each point belongs to
   exactly one tile.
4. **Store.** Give each surviving feature its identifier (§6).

The outputs of neighbouring tiles therefore meet exactly at tile edges and never overlap.
The function sees whole shapes up to the buffer, so any threshold it applies to a merged
shape, such as a minimum area, must be applied **before** returning. Clipping comes after.

A shape wider than the buffer is merged in pieces, one per tile it crosses, and each piece
is clipped. This is the accepted cost of partitioning. What it buys:

- the work per tile is bounded;
- tiles are independent, so they run in parallel;
- a tile can be recomputed on its own (§12).

Use it for merges and anything else that needs neighbours and can bear a seam.

### Whole recipe

```rust
recipes.whole(name, inputs, version, |collected: Collected| -> Vec<Feature> { … });

impl Collected { pub fn take(&mut self, input: &str) -> Vec<Feature>; }
```

The function runs once over every feature of every input, and what it returns is stored
as it is, numbered in the order it was returned. This is the partition turned around: the
function sees the same thing wherever a shape lies, so nothing depends on where a tile edge
falls, and its outputs are stored whole. A tile that draws one clips it, and the tile
beside it clips the same shape, so the two meet on the edge exactly and there is nothing
to hide there. The price is memory: every input is held at once, and every output. Use it
for the work that has to agree across tiles — fusing neighbours, joining lines end to end —
which is what the generalization chains (§9) are made of.

```rust
recipes.whole_stored(name, inputs, version, |stored: Stored| -> Outputs { … });

impl Stored<'_> { pub fn input(&self, input: &str) -> &Collection; }
type Outputs<'a> = Box<dyn Iterator<Item = Feature> + Send + 'a>;
```

The same shape without its price, for inputs too many to hold. The function is given its
inputs where they are stored, to scan and to read a feature of again by its identifier, and
makes its outputs one at a time; the engine holds nothing of the inputs and stores each
output as it is made. It suits the work that needs little of each feature to decide: the
gazetteer's merge (`docs/search.md` §5) keeps a key for every candidate, sorts the keys,
and reads the candidates of a group again when its turn comes. Measured on 2026-11-24 over
291,243 candidates, that took the recipe from 304 MB to 86.

### What the engine does, and what the function does not

The function never sees threads, files, identifiers, partitioning, clipping or staleness.
The engine handles all of them. The same function is therefore correct whether it runs on
one core or all of them, for the first time or as a partial rebuild.

## 9. Generalization chains

A **chain** is a series of recipes, one per zoom level, each reading the level above it. They
are `whole` recipes, except where an area chain is declared `piecewise` (below). There are two kinds, for areas and for lines. They are built from recipes and are
not a fifth shape.

For a chain over the collection `S`, level `z` is named `S.z<z>`:

- it is a whole recipe, run over everything the level above holds;
- it reads `S.z<z+1>`, or `S` itself at the top level;
- its features have the zoom range `[z, z+1)`, and are stored whole: the renderer clips
  them to each tile it draws, as it does every other collection.

A `generalize` block says which kind it is with `kind`, `areas` (the default) or `lines`, and
may carry a `filter`, a condition a feature of `S` has to satisfy to enter the top level.

Each level reads the one above, which has already been reduced, so the work stays about
the same all the way down.

### Area chain

| Parameter | Meaning | Default |
| --- | --- | --- |
| `by` | The attribute neighbours must share to be merged. | required |
| `values` | The values of `by` that enter the chain. Empty means all of them. | all |
| `minzoom` | For each value, the lowest level it appears on. | `bottom` |
| `top`, `bottom` | The highest and lowest levels. | 12, 1 |
| `merge_down_to` | The lowest level that merges. Below it, shapes are only simplified. | 4 |
| `gap` | How far neighbours are dilated to find each other. | 1.1 px |
| `tolerance` | How far simplification may move an edge. | 1 px |
| `min_area` | The smallest area kept, on levels that merge. | 32 px² |
| `min_area_unmerged` | The smallest area kept, on levels that do not merge. | 16 px² |
| `keep` | Attributes kept on a merged shape where every part agrees. | none |
| `corners` | How the erosion leaves a corner: `mitred`, or `bevelled`. | `mitred` |
| `piecewise` | Builds level `z` as a `partition` recipe over the tiles this many zooms up, for a collection too large to hold. Its shapes are cut at those tiles' edges. | none: `whole` |

Level `z` does these steps in order, which are those of the PostGIS materialized views of
the basemap of [Baremaps](https://github.com/baremaps/baremaps), a Java project:

1. Keep features whose `by` value is in `values` with a `minzoom` no higher than `z`, and
   whose area is at least the threshold. Nothing is dropped after this step: what a level
   makes small is drawn at that level and dropped by the level below when it reads it.
2. If `z ≥ merge_down_to`: simplify each feature by `tolerance` (preserving topology), group
   the features by their `by` value, dilate by `gap`, union each group, then erode by `gap`
   less a tenth of a pixel. Eroding less than was dilated leaves every shape a tenth of a
   pixel wider on each side, so nothing leaves a level narrower than a fifth of a pixel.
3. Simplify each result by `tolerance`, preserving topology.
4. Tag each result with `by` and with the `keep` attributes its parts agreed on.

Simplifying before the buffer as well as after it is what keeps the vertex count down: the
dilation then works on a coarse ring, and the second pass runs on offset curves that are
already coarse. The mitre joins of the buffer are limited as GEOS limits them, at five times
the distance.

### Line chain

| Parameter | Meaning | Default |
| --- | --- | --- |
| `by` | The attribute lines must share to be merged. | required |
| `values` | The values that enter the chain. | all |
| `minzoom` | For each value, the lowest level it appears on. | `bottom` |
| `top`, `bottom` | The highest and lowest levels. | 12, 1 |
| `tolerance` | How far simplification may move a line. | 1 px |
| `min_length` | The shortest line kept for its own sake: a size, or stops. | 2 px |
| `collapse_up_to` | The highest level drawn as a network. | none |
| `flow` | Which way the lines run: `either`, or `downstream`. | `either` |
| `keep` | As for areas. | none |

`min_length` may change from level to level, written as stops, a level and a size and a level
and a size, `[4, 16, 8, 2]`: linear between two stops, and held at the first below it and at
the last above it. That is not how a theme's width stops read, which are zero below their
first stop and double with each zoom past their last.

Level `z` does these steps in order:

1. Keep the lines whose value is admitted at `z`.
2. Join lines that share a `by` value and meet end to end. On a level drawn as a network,
   instead collapse and follow them, as below.
3. Simplify by `tolerance`.
4. Drop what is shorter than `min_length` and joins no two other lines. On a level drawn as
   a network, what is measured is the stroke a line is on.
5. Tag as for areas.

A road is not one line. Step 2 stops at every junction and wherever the value changes, so at
a small scale a road is long lines and, between them, stretches shorter than anything worth
drawing: the kilometre where a trunk road is a motorway round a town, the stretch between
two roundabouts, the two carriageways a road parts into for a while. Dropped for their
length, they would leave the road in pieces. So step 4 keeps a short line while it joins two
others: while its ends are more than `tolerance` apart, and each lies within `tolerance` of
an end of another line of the level that is kept, of any value, the two not being one line.
What it drops then leaves no hole wider than `tolerance`: a line that ends in the air or
stands alone, and a line no longer than `tolerance`, the arc of a roundabout, whose
neighbours still end within reach of one another without it. Dropping a line can leave one
it held joining nothing, so they are dropped until none is left.

### Lines as a network

At a small scale the lines a level holds are wrong in two ways at once. The two carriageways
of a motorway, a few dozen metres apart, are one line drawn twice. And step 2 stops at every
junction, so a motorway across a continent is a few hundred pieces, each read as a road of
its own: before this, a tile at zoom 4 held six thousand motorway lines of four positions
each. On the levels up to `collapse_up_to`, step 2 is three steps, each among the lines of
one `by` value, and each across gaps no wider than `tolerance`:

1. Collapse: the lines are taken longest first, and a stretch of one that runs beside a line
   taken before it -- within `tolerance`, and within 30 degrees of its direction -- is
   dropped. The longer carriageway is drawn, and the other only where it leaves it; a line
   that crosses another, or leaves it at a junction, is kept whole.
2. Follow: the lines, and what is left of them, are joined into strokes through the places
   where their ends meet. With `flow: either`, where more than two ends meet the two that
   continue one another most nearly straight are joined, then the next two, while a pair
   turns by no more than 60 degrees: a motorway runs on through every interchange it runs
   straight through. With `flow: downstream`, only the finish of a line is joined to the
   start of another, and where several flow into one it is joined to the one with the
   longest way upstream, as a geographer reckons a main stem: a river runs from its source
   to its mouth, and a tributary stops where it joins it.
3. Judge: step 4 joins the lines of every value into strokes the same way and judges each
   stroke, not each line, against `min_length`. A road changes class along its way, a
   motorway round each town and a trunk road between them, and each stretch is a line of
   its own; judged one by one, every stretch of a long road could be too short to keep, and
   the road would go.

`min_length` then chooses by length, which is the one measure OpenStreetMap holds for every
road and river alike. The basemap's roads are a network up to 8 with a bar of 32 pixels at 4,
and its rivers up to 9, downstream, with 64 at 3: the length of the Rhine, the Danube or the
Mississippi as the stroke that runs down it, not the length of the ways it is mapped as.

### Accumulated error

A level is simplified from the level above, which was simplified too. The tolerance halves
with each level up, so the total displacement at level `z` is less than twice that
level's tolerance. The default is therefore under 2 px.

## 10. The map document

The map document is JSON. It describes what the tiles contain and how they are styled. For
this pipeline, what matters is its **layers**:

- A layer draws one **source layer** of the tiles.
- For each source layer, exactly one layer declares where its features come from, as a
  list of **queries**.

| Query member | Meaning |
| --- | --- |
| `minzoom`, `maxzoom` | The zoom range of the query, half-open. |
| `from` | The collection to read. For a generalized source layer, the chain's source; see below. |
| `filter` | A condition in the document's expression language, for example `["==", ["get", "highway"], "motorway"]`. |
| `simplify` | A simplification tolerance, in pixels. |
| `drawable` | When true, keep only features carrying at least one attribute the map draws with at that zoom. |

A layer may also declare a `generalize` block. It defines a chain (§9) over the query's
`from`, with the parameters named as in §9. The queries of that source layer then read the
chain's level `from.z<z>` at every zoom from `bottom` to `top`, and `from` itself above
`top`.

The document never lists the attributes a query projects. They are worked out from the
document itself: at each zoom, the attributes the styling reads, plus any a layer asks to
carry in `attributes`.

`terrain.tiles` and `bathymetry.tiles` name archives of relief tiles that are added to every
tile (§11), each of their layers at the zooms some layer of the style draws it: the tileset
describes a traced layer from the first zoom it is drawn at to the last, and the tiles carry it
there and nowhere else. An archive is traced at every zoom it can be, the contours from zoom 0,
and the style says how far down they are worth drawing.

The renderer refuses these members, because it cannot honour them:

- `where` on a query;
- `database` and `schema` on the document;
- `dem`, `demTileSize` and `demMaxzoom` on `terrain` and `bathymetry`. Relief is traced into
  an archive first, by its own program, `arpentry-relief`.

## 11. Rendering

### The tile source

```rust
pub trait TileSource: Send + Sync {
    /// The uncompressed vector tile at `coord`, or `None` where there is nothing.
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError>;

    /// A superset of the tiles at `zoom` that are not `None`, iterable in tile id order,
    /// among those meeting `area`. The area is a hint: a source may look only near it,
    /// and may still answer with tiles outside it, which `Coverage::meeting` drops.
    fn coverage(&self, zoom: u8, area: Rect) -> Coverage;
}
```

There are five implementations:

| Source | Tiles | Coverage |
| --- | --- | --- |
| `Renderer` | Made from a map document and a data directory, as specified below. | Tiles whose buffered area meets a feature of a collection read at that zoom. |
| `Archive` | Read from a tile archive and decompressed. | The tiles the archive holds. |
| `Overzoom` | The tiles of another source, and past the deepest zoom it holds, tiles cut from that zoom's and magnified. | Its source's coverage, and past its deepest zoom the tiles under those it covers there. |
| `Concat` | The tiles of its sources, laid end to end in order. `None` when all of them are `None`. | The union of its sources' coverage. |
| `Drawn` | The tiles of another source with each layer kept over the zooms it is given, copied without being decoded, and every other layer dropped. `None` when nothing is left. | Its source's coverage at the zooms some layer is kept at, and nothing at the others. |

`Concat` is correct because an encoded vector tile is nothing but a sequence of layers: two
tiles laid end to end form one tile holding the layers of both. No layer name appears in
two sources, because the document refuses a source layer declared twice. So relief joins
the rest of the map without being decoded.

### Rendering a tile

The document is parsed before a renderer sees it. `Renderer::open(tileset, data)`, given the
tileset the document describes, checks everything else that can be checked once:

- every filter compiles;
- every `from` names a collection that exists, including every level of every chain.

Once open, the renderer makes the tile at `(z, x, y)` like this, for each source layer in
the order the document first draws it:

1. **Select.** For each query whose zoom range holds `z`, query `from` (or its chain level)
   over the tile area grown by the tile buffer, at zoom `z`.
2. **Filter.** Keep the features that satisfy `filter` and, when asked, `drawable`.
3. **Project.** Keep only the tags the document needs at `z` (§10). Internal tags are never
   kept.
4. **Shape.** Move into tile coordinates, clip to the tile and its buffer, simplify by
   `simplify` pixels, and drop what comes out empty.
5. **Collect.** The layer is the features of all its queries, in query order. An empty layer
   is left out.

The tile is the encoded non-empty layers. `None` if there are none.

Tiles are 4096 units across, and the tile buffer is 256 units on each side. The deepest zoom
rendered is written 64 times finer, since any zoom past it is cut from its tiles (`docs/serving.md` §3.D). Feature identifiers are written only when the document asks for them.

### Drivers

- **Serve (pull).** The server answers `/tiles/{z}/{x}/{y}.mvt` with the gzipped tile of
  `Concat[Renderer, Drawn(relief archive)…]`, or with an empty response. It also answers the style
  and the tile description derived from the document.
  - `--watch` reloads the document when it changes. It runs `derive`, which builds what the
    change made stale, opens a new renderer, and swaps it in. If any step fails, it keeps
    serving the previous one and prints why.
  - Nothing is cached: every request renders its tile.
- **Export (push).** For each zoom, the exporter takes `coverage(z, area)`, keeps the tiles
  meeting the area, in tile id order,
  renders the tiles in parallel, and writes the non-empty ones, gzipped and still in tile id
  order, to one archive. Rendering is deterministic and the order is fixed, so the same
  inputs give the same archive.

## 12. Staleness

`derive` builds the collections a set of recipes describes. It does this in steps:

1. **Check the set.** Refuse a cycle, an input that is neither imported nor produced by a
   recipe, and two recipes with the same name. Where collections are named, keep only the
   recipes that write them and, through their inputs, the ones those read from.
2. **Find what is stale.** A recipe's output is stale when any of these holds:
   - it does not exist;
   - its provenance names a different version, or other inputs;
   - an input's current generation differs from the one recorded;
   - one of its inputs is being rebuilt in this run.
3. **Rebuild.** Stale recipes run in dependency order, independent ones at the same time.
   Each output replaces the old one when it is complete. When a recipe fails, its old output
   stays, the recipes that depend on it do not run, and the rest continue.

A recipe's version comes from one of two places:

- **Chains declared in the document**: a hash of their parameters and of the version of the
  chain's algorithm. Editing a `generalize`
  block rebuilds that chain and nothing else.
- **Recipes written in code**: a string chosen by the author, and bumped when the function
  changes. `derive --force <name>` rebuilds a recipe, and what depends on it, regardless.

## 13. Changes

None of this section is built: a collection is rebuilt whole. It states how the design admits updates
without starting over, and it is the reason for the identifier rules in §6 and the reach
limit on `join`.

A **change set** for a collection is two things: the identifiers removed, and the features
added. A modification is a removal plus an addition. Each recipe shape has a rule that turns
a change set in its inputs into a change set in its output. It recomputes only what the
change can reach:

| Shape | A change in an input… | Relies on |
| --- | --- | --- |
| `map` | …is passed through: a removed identifier removes the output with that identifier, and an added feature goes through the function. | outputs keep input identifiers |
| `join` | …of the input, is passed through as for `map`. …of a probe, re-runs every input feature whose reach meets the changed features' envelopes. | the reach limit; the spatial index of the input |
| `partition` | …marks as dirty every tile whose buffered area meets a changed feature's old or new envelope. Dirty tiles run again, and their outputs replace the old ones. | outputs identified by tile |
| `whole` | …runs the recipe again over everything: the function saw every feature, so any of its outputs may depend on the change. | nothing |
| rendering | …marks as dirty every tile, at every zoom the reading layers draw, that the old or new envelopes meet. | nothing |

Chains follow from the whole rule: a change in the source rebuilds every level, which is
what a chain costs to keep exact across tiles.

For the OSM import, a moved node changes every way that references it. So the import would
keep an index from nodes to the ways that reference them, beside the index from nodes to
locations.

On disk, a changed collection would be its immutable base plus a small collection of
changes, merged when read and folded into the base from time to time. The code rebuilds
instead. It already stores everything these rules need: stable identifiers,
tile-derived identifiers on partition outputs, and provenance.

## 14. Example: a basemap from OSM

These recipes, abridged from `crates/arpentry-basemap/src/lib.rs`, produce collections a
general-purpose basemap reads. Everything else it needs is in its map document. The basemap's
own set is longer: it has the borders, the sea, the ice sheet and the cities apart from the
other points, and a second flavor that reads Overture's collections in place of
OpenStreetMap's (`ARPENTRY_FLAVOR=overture`).

```rust
pub fn recipes() -> Recipes {
    let mut r = Recipes::new();

    // Subjects: a way already covered by a multipolygon with the same key is left out.
    for key in ["landuse", "leisure", "natural", "amenity"] {
        r.map(key, "osm.areas", "1", move |f| {
            (f.has(key) && !f.has(&format!("_covered:{key}"))).then(|| f.to_owned())
        });
    }
    for key in ["highway", "railway", "waterway"] {
        r.map(key, "osm.lines", "1", move |f| f.has(key).then(|| f.to_owned()));
    }

    // Places and points of interest. The rank becomes a zoom range, so one collection
    // serves every zoom and the index skips what is not drawn yet.
    r.map("point.node", "osm.points", "1", |f| rank(f.to_owned()));
    r.map("point.area", "osm.areas", "1", |f| {
        let at = label_point(f.geometry())?;
        rank(f.to_owned().with_geometry(at))
    });

    // The zone each building stands in, looked up once instead of on every tile.
    r.join("building", "osm.areas", &["landuse"], 0.0, "1", |f, probes| {
        if !f.has("building") { return None; }
        let at = label_point(f.geometry())?;
        let zone = probes.containing("landuse", at, |_| true)
            .min_by(|a, b| area(a).total_cmp(&area(b)));
        Some(f.to_owned().with("zoning", zone.and_then(|zone| zone.get("landuse"))))
    });

    r
}

/// Gives a feature the zoom range its rank earns, or drops it if it earns none.
fn rank(feature: Feature) -> Option<Feature>;
```

The map document then reads:

- `landuse`, with a `generalize` block (an area chain by `landuse`) for zooms 6 to 12,
  below which the ground is drawn from a land cover of the whole world;
- `highway`, with a line chain by `highway` whose `minzoom` admits motorways at 4 and residential streets at 11;
- `point.node` and `point.area`, as two queries of the `point` source layer;
- `building` from zoom 13.

A map that needs recipes of its own is its own program. It hands its recipes to the
command-line tool's entry point, `arpentry_cli::run(&recipes())`. A map that needs only filters,
chains and zoom ranges needs no code at all.

## 15. Command line

| Command | Reads | Writes |
| --- | --- | --- |
| `import <file> <data>` | a file in a supported format, chosen by its extension -- `.osm.pbf`, `.shp`, `.parquet`, `.tif` or a directory of them with `--at-least <value>`, or the text form's, `.geojsonl`, `.geojsons`, `.ndjson` or `.jsonl` -- or `-` for the text form on standard input; with `--overture`, a theme of Overture's or a directory of them | for OSM, `osm.points`, `osm.lines` and `osm.areas`; for Overture, `overture.points`, `overture.lines` and `overture.areas`; otherwise one collection, named after the file or by `--name` |
| `cat <data>/<name>` | one collection | GeoJSON features on standard output |
| `info <data>/<name>` | one collection | its header |
| `derive <map> <data> [<collection>...]` | the recipes and the map's chains | the stale collections, or those of the named ones and what they are built from |
| `serve <map> <data>` | collections and relief archives | tiles over HTTP |
| `export <map> <data> <archive>` | collections and relief archives | one tile archive |

The program has other commands, which are not the pipeline's: `compile` prints what a map
document derives, `index`, `wikidata` and `item` are the gazetteer's (`docs/search.md`), and
`route` the routing archives' (`docs/routing.md`).

Each command does one thing and exits, except `serve`. Each prints a one-line summary to
standard error and nothing else unless something failed, so the output of `cat` can be
piped.

## 16. Crates

| Crate | Holds |
| --- | --- |
| `arpentry-index` | The packed spatial index (§5). |
| `arpentry-collection` | `Collection`, `CollectionWriter`, `Feature`, the on-disk format, and the text form (§7). |
| `arpentry-shapefile` | The shapefile reader: the `.shp` geometries, the `.dbf` attributes, and the `.cpg` and `.prj` sidecars. |
| `arpentry-geoparquet` | The GeoParquet reader. |
| `arpentry-dem` | The raster reader, GeoTIFF among its formats. |
| `arpentry-import` | The importers. `import_osm` covers the four passes, node locations, area assembly, `_covered` and `_boundary:admin_level`. `import_shapefile` connects the shapefile reader. `import_text` reads the text form. Each binary format adds one more importer. |
| `arpentry-generalize` | Geometry at a scale, as pure functions: simplify, merge areas, merge lines, label point. |
| `arpentry-pipeline` | `Recipes` and `derive`; chains; `TileSource` and its five implementations; `Map`, which opens a document and composes them; `AsyncArchive`, an exported archive read by awaiting; the export loop. |
| `arpentry-basemap` | The recipes of §14. |
| `arpentry-maplibre` | The map document, as §10 describes it, the expression language, the vector tile encoder, and the analysis of the attributes each layer needs. |
| `arpentry-cli` | The commands of §15, the HTTP server, and `arpentry_cli::run`. |

`arpentry-store` supplies the mapped logs and maps the collection and the import are built
on. `arpentry-osm` supplies the file readers and geometry builders the import uses.
`arpentry-pmtiles` supplies the archive reader and writer.

A new binary format follows the pattern `arpentry-osm` sets. It gets a crate of its own
that reads the format, and writes it when needed, without knowing about collections.
`arpentry-import` connects that crate to collections.

## 17. Order of work

The order the pipeline was built in. Steps 1 to 6 are done, the planet included
(`docs/planet.md`); step 7 is not. Each step ends with a check that needs nothing from later
steps.

1. **Collections.** The spatial index, the collection, its text form, `import -`, `cat`
   and `info`.
   - Importing what `cat` wrote gives back the same features.
   - `query` returns exactly the features a scan over envelopes would.
2. **Import.** The three OSM collections, with `_covered`.
   - Counts per subject key are stable from run to run.
   - Every area is a valid polygon.
3. **Rendering at zoom 13 and above.** `Renderer`, `serve`, and relief through `Concat`.
   Most layers there read the imported collections through filters.
   - A tile from `serve` has the same bytes as that tile from `export`.
4. **`map`, `join` and `derive`.** Subjects, points, buildings.
   - A second `derive` does nothing.
   - Bumping one version rebuilds that recipe and its dependents, and nothing else.
5. **Chains.** `arpentry-generalize`, `partition` and `whole`.
   - Review zooms 1 to 12 by eye, and time each level.
   - Partition seams are looked for on purpose at zooms 4 to 8.
6. **Export at scale.** Coverage and the ordered write, on a country and then the planet.
   Measure import, derive, disk and export before optimizing anything.
7. **Changes (§13)**, when updates are wanted.

## 18. Open questions

- **Recipes in the document.** Should `map`-shaped recipes (a filter plus computed
  attributes) also be declarable in the map document, so that more maps need no code?
- **Value interning.** Interning values as well as keys would shrink collections and speed
  up filters. Measure before deciding.
