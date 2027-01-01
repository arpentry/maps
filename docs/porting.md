# What was ported, and how it differs

Several crates carry over modules of [Baremaps](https://github.com/baremaps/baremaps), a Java
project under the Apache License 2.0 that this one grew out of: most of what was carried over
has the same author. Two modules come from elsewhere: the topology preserving simplifier is a
port of [JTS](https://github.com/locationtech/jts)'s, and the R-tree it searches one of
[rtree.c](https://github.com/tidwall/rtree.c). This page says what each came from, what
it does here, and where it departs. [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) has
the licences.

| Crate | From |
| --- | --- |
| `arpentry-osm` | `baremaps-openstreetmap` |
| `arpentry-dem` | `baremaps-dem`, and the GeoTIFF reader that fed it |
| `arpentry-pmtiles` | `baremaps-pmtiles` |
| `arpentry-maplibre` | `baremaps-maplibre` |
| `arpentry-relief` | the `dem export` command |
| `arpentry-store` | the dense map, the log and the memory of `baremaps-data` |
| `arpentry-basemap` | the `basemap` directory, at commit `ecbc362` ([its README](../crates/arpentry-basemap/map/README.md)) |

The modules that still follow a Java one say so at their top, with the file it is. What the
rest took its inspiration from is in [NOTICE](../NOTICE).

## arpentry-osm

Readers for `.osm.pbf`, `.osm`/`.osc` and replication state files, plus the geometry builders.

`pbf::Reader` is the way into a PBF file. Opening one indexes it -- a walk over the block
headers that skips the payloads -- after which blocks are asked for by number, so any thread
pool can decode them at once (`par_blocks` behind the `rayon` feature is one already written).
It is stated over the `ReadAt` capability from `arpentry-io` rather than a file, so a memory
map or an in-memory extract reads the same way. `pbf::stream` covers sources that cannot seek,
more slowly.

Blocks hand out borrowed views -- `node.tags()` yields `&str` into the block's own string
table -- so walking a file allocates nothing per entity. `entities()` is the ergonomic path
that copies into the owned model.

To see where the time goes on a real extract:

```sh
cargo run --release -p arpentry-osm --features rayon --example count -- planet.osm.pbf
```

The osm-testdata grid fixtures are vendored under `crates/arpentry-osm/tests/data/osm-testdata`
(public domain, PDDL). Two suites read them: the crate's own, which checks the geometry
builders on the 84 valid cases in both formats, and `arpentry-import`'s, which runs all 130
cases through `import_osm` and checks what the pipeline relies on -- every case imports, every
area is a valid polygon, identifiers follow the element they came from, and the valid cases
import the shapes they expect.

## arpentry-dem

A `Grid` of samples, marching-squares contours traced for every level in one sweep,
`hillshade`, and the Terrain-RGB and Terrarium encodings; the mesh generator was left out.
`geotiff::GeoTiff` samples a GeoTIFF over a Web Mercator rectangle with bicubic interpolation,
reading only the strips or tiles beneath it. Its fixtures are written with GDAL
(`crates/arpentry-dem/tests/data/generate.py`).

## arpentry-pmtiles

A `Reader` that opens an archive over any `ReadAt` in one 16 KB read and answers tiles by
coordinate from any number of threads; an `AsyncReader` that does the same over an
`AsyncReadAt` -- an archive on a bucket through `arpentry_io::Http`, behind its `http` feature,
or a file on tokio's blocking pool through `arpentry_io::Blocking`; and a `Writer` that takes
tiles in any order, stores repeated contents once, collapses runs, and derives the header from
the tiles it was given. The two readers drive one sans-I/O walk over the directories, so the
lookup exists once.

Tiles pass through both as stored, so a server forwarding them never decompresses. `TileCoord`
and `TileId` are the two names a tile has and convert both ways. Brotli and zstd are opt-in
features; gzip is built in. `tests/interop.rs` checks written archives against the `pmtiles`
command line tool from [go-pmtiles](https://github.com/protomaps/go-pmtiles) when it is
installed.

```sh
cargo run --release -p arpentry-pmtiles --example show -- planet.pmtiles
```

## arpentry-maplibre

The formats a MapLibre map is made of.

- `vectortile` writes Mapbox Vector Tiles straight to bytes and reads them without copying:
  walking a tile borrows its names, keys and strings, and only asking for a geometry allocates.
- `expression` is the style specification's expression language, parsed once into an enum that
  is evaluated against a feature, walked by an analysis, or written back as it was read.
- `style`, `tileset` and `tilejson` are the documents, kept lossless.
- `map` is the document a map is described in once, and the compilers that derive the style
  and the tileset from it: for each source layer and zoom, the collection a query reads, its
  filter, and the attributes it keeps, worked out from what the style reads at that zoom. A
  layer's `generalize` block declares a chain, whose levels the queries read below its top.

`tests/data/basemap.json` is the reference basemap's own map, and `arpentry compile` turns one
into the documents:

```sh
cargo run -p arpentry-cli -- compile map.json tileset > tileset.json
```

## arpentry-relief

One program that reads an archive of Terrarium tiles, traces every map tile over a bounding
box (the ground the archive covers by default), and writes them as one clustered archive of
gzipped vector tiles with the two layers of one relief, in the shape the basemap styles.

- **The terrain** is the land, shaded and contoured into `hillshade` and `contour` from an
  archive such as Mapterhorn's.
- **The bathymetry** is the sea floor, banded by depth and contoured into `bathymetry` and
  `isobath` from an archive built from a global grid such as GEBCO. It is not shaded, because
  the sea floor has no slope to catch the light at the scales it is looked at.

The levels, intervals and tags are the Java tracer's, so either archive is a drop-in for the
one it produced. Where it departs from the Java output is `--simplify`: what is traced off a
grid has a vertex at every cell a boundary crosses, and dropping the ones within half a pixel
of the line through their neighbours (the default) halves the tiles without moving anything a
screen can show; `--simplify 0` writes the geometry as traced. Tiles are traced on every core
and written in tile id order.

```sh
cargo run --release -p arpentry-relief -- mapterhorn.pmtiles terrain.pmtiles
cargo run --release -p arpentry-relief -- --relief bathymetry gebco.pmtiles bathymetry.pmtiles
```
