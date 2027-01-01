<img src="docs/logo.svg" alt="The Arpentry logo: a drafting compass" width="96">

# Arpentry Maps

Arpentry makes maps of the world from open data and serves them. It reads OpenStreetMap or
Overture Maps, draws vector tiles, and answers what is on the map and how to get across it,
from files that a server need not load: each answer is a few range reads of an archive on disk
or in object storage.

It is what [www.arpentry.com](https://www.arpentry.com) is drawn, searched and routed with:

- **A map pipeline.** Import source data into collections, derive others from them, and render
  tiles from a map document, on request or into one [PMTiles](https://github.com/protomaps/PMTiles)
  archive. The document gives the MapLibre style and the tiles together.
- **A basemap**, with sixteen palettes, drawn from either source.
- **Search**: a gazetteer answering *where is this?* from the first letters.
- **Routes** for a car, a bicycle or a walker, the **tours** of a fleet, and **circuits** that
  cover every road of a region.
- **What Wikidata says** of the places on the map, from its dumps.
- **Three Cloudflare Workers** that answer all of it from object storage: the tiles, the places
  and the routes.

All of it is Rust, a Cargo workspace under `crates/`; `apps/` holds how the three Workers are
deployed. The page at `www.arpentry.com` and its accounts are not in this repository. No crate is published and no interface is stable yet: the version is
0.1.0, and archives change format when they need to.

## Quickstart

You need [rustup](https://rustup.rs/), which installs the compiler `rust-toolchain.toml` pins,
and a C compiler. This imports a test file of a few shapes that comes with the repository, and
downloads no map data:

```sh
cargo run -p arpentry-cli -- import crates/arpentry-osm/tests/data/sample.osm.pbf data
cargo run -p arpentry-cli -- cat data/osm.areas
cargo run -p arpentry-cli -- serve docs/quickstart/map.json data
```

Open <http://localhost:9000>: a point, a line and six areas, near 0° N 0° E. The viewer takes
MapLibre from a CDN. [`map.json`](docs/quickstart/map.json) is the whole document; add
`--watch` to `serve` and edit it. To write the tiles into an archive instead:

```sh
cargo run -p arpentry-cli -- export docs/quickstart/map.json data quickstart.pmtiles
```

**A real map needs data you fetch**: an OpenStreetMap extract, for a start.
[docs/basemap.md](docs/basemap.md) draws the basemap for a region, with its search and its
routes, and says what stands in for the data you leave out. [docs/planet.md](docs/planet.md)
does it for the world, on a large server.

**The Workers** need Node (`.node-version` says which), the packager, and archives to serve. Each
app's README says how to run it and what it reads, and [docs/deploying.md](docs/deploying.md) how
to deploy your own.

## Layout

The crates, from the formats up:

| Crate | What it is |
| --- | --- |
| **Formats** | |
| [`arpentry-osm`](crates/arpentry-osm) | the OpenStreetMap formats: PBF, XML and replication |
| [`arpentry-shapefile`](crates/arpentry-shapefile) | ESRI shapefiles: the geometries of the `.shp` file and the attributes of its dBASE table |
| [`arpentry-geoparquet`](crates/arpentry-geoparquet) | GeoParquet: the rows of a Parquet table, their geometries decoded from well-known binary |
| [`arpentry-dem`](crates/arpentry-dem) | elevation: GeoTIFF and terrain tile reading, contours, hillshade |
| [`arpentry-pmtiles`](crates/arpentry-pmtiles) | PMTiles archives: a tileset in one file |
| [`arpentry-maplibre`](crates/arpentry-maplibre) | vector tiles, style expressions, styles and tilesets, and the map document they are derived from |
| **Foundations** | |
| [`arpentry-io`](crates/arpentry-io) | the `ReadAt` and `AsyncReadAt` capabilities positioned readers are stated over, and an HTTP range source |
| [`arpentry-store`](crates/arpentry-store) | collections keyed by `u64` in mapped files, and files mapped read-only |
| [`arpentry-index`](crates/arpentry-index) | spatial indexes over rectangles: an R-tree, and a packed one read in place |
| [`arpentry-script`](crates/arpentry-script) | evaluates a JavaScript module into the JSON it exports: how a map document written as ES modules is read |
| **The pipeline** | |
| [`arpentry-collection`](crates/arpentry-collection) | collections of features: written once, read by area in place, and their text form |
| [`arpentry-import`](crates/arpentry-import) | importers: OpenStreetMap PBF, shapefiles, GeoParquet, rasters and the text form |
| [`arpentry-generalize`](crates/arpentry-generalize) | geometry at a scale: simplify, merge areas and lines, label points |
| [`arpentry-pipeline`](crates/arpentry-pipeline) | recipes and `derive`, generalization chains, the renderer, relief archives, export |
| [`arpentry-basemap`](crates/arpentry-basemap) | the binary `arpentry-basemap`: the recipes and the document of a general-purpose basemap |
| [`arpentry-relief`](crates/arpentry-relief) | the binary `arpentry-relief`: traces the land or the sea floor from terrain tiles into vector tiles |
| [`arpentry-cli`](crates/arpentry-cli) | the binary `arpentry`: the commands of the pipeline, the tile server, and `run` for a map with recipes of its own |
| **What is asked of a map** | |
| [`arpentry-gazetteer`](crates/arpentry-gazetteer) | the named features of a source tagged as OpenStreetMap tags them, its import or Overture's features, as the entries a gazetteer is built from |
| [`arpentry-search`](crates/arpentry-search) | the gazetteer: an immutable archive answering *where is this?* from a prefix ([search.md](docs/search.md)) |
| [`arpentry-wikidata`](crates/arpentry-wikidata) | an archive of the Wikidata items a map links to, built from the Wikidata and Commons dumps ([wikidata.md](docs/wikidata.md)) |
| [`arpentry-routing`](crates/arpentry-routing) | road routing: a customizable contraction hierarchy on a nested-dissection order, built into an archive a route reads a few blocks of ([routing.md](docs/routing.md)) |
| [`arpentry-vrp`](crates/arpentry-vrp) | vehicle routing: tours for a fleet by ruin and recreate, over a matrix of times, or over a routing archive's roads ([tours.md](docs/tours.md)) |
| [`arpentry-postman`](crates/arpentry-postman) | circuits, the Chinese postman problem: a closed walk over every road of a region, each way or once ([circuits.md](docs/circuits.md)) |
| [`arpentry-worker`](crates/arpentry-worker) | the Cloudflare Worker of the tiles, the places and the routes, one crate deployed three times |

### Apps

One Worker each, all from `arpentry-worker`. The map they serve is drawn from what Overture Maps publishes:

| App | Arpentry's own | What it is |
| --- | --- | --- |
| [`apps/tiles`](apps/tiles/README.md) | `tiles.arpentry.com` | the map as it is drawn: tiles, styles, sprites and glyphs |
| [`apps/places`](apps/places/README.md) | `places.arpentry.com` | what is on the map: search, Wikidata items, and what is around a point |
| [`apps/routes`](apps/routes/README.md) | `routes.arpentry.com` | how to get across it: routes, tours and circuits, for a car alone |

## Documentation

[docs/](docs/README.md) has the index: how each part works and why, and what is planned. The
crates document themselves; `cargo doc --workspace --no-deps --document-private-items --open`
builds their pages.

## Contributing

The code is yours to use, change and fork. [CONTRIBUTING.md](CONTRIBUTING.md) has the setup, the
checks CI runs and the conventions, and says how to reach us.
[SECURITY.md](SECURITY.md) says how to report a vulnerability.

## Licence

The code is under the [Apache License 2.0](LICENSE). [NOTICE](NOTICE) says what is ported, most of it
from [Baremaps](https://github.com/baremaps/baremaps), and credits the projects and papers the rest
took its inspiration from. [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) lists the few
files that are someone else's, with their licences.

The data is not ours to license. A map made with this code owes its sources what they ask,
credit above all: "© OpenStreetMap contributors" for OpenStreetMap, whose
[ODbL](https://www.openstreetmap.org/copyright) also covers the databases derived from it, and
the credits of Overture Maps, Mapterhorn, GEBCO, Wikimedia and others where they are used.
[docs/data.md](docs/data.md) has each source and its terms.
