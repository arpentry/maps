# Drawing the basemap

`arpentry-basemap` draws a general-purpose map from OpenStreetMap or from Overture Maps. This
page says what data it reads, where each comes from, and the commands that turn them into a
map. [pipeline.md](pipeline.md) specifies the stages behind the commands, and
[the README beside the modules](../crates/arpentry-basemap/map/README.md) says how the document
is laid out.

`arpentry` is the same command line with no recipes of its own: a map whose document needs
only filters, chains and zoom ranges needs nothing more. `arpentry-basemap` adds the recipes of
`crates/arpentry-basemap/src`.

## A region, from OpenStreetMap

Everything here but the build needs data you fetch. The commands run from
`crates/arpentry-basemap`, whose `data` directory git ignores. The document looks for its relief
there (`map/config.js`), so keep the collections there too.

```sh
cargo build --release -p arpentry-basemap -p arpentry-cli -p arpentry-relief
export PATH="$PWD/target/release:$PATH"
cd crates/arpentry-basemap
```

**1. Import a PBF extract**, such as one of [Geofabrik's](https://download.geofabrik.de/), into
`osm.points`, `osm.lines` and `osm.areas`:

```sh
arpentry-basemap import region.osm.pbf data
```

**2. Import the sea and the ice**, or stand empty collections in for them. An empty one draws
nothing, which is what an inland region needs:

```sh
arpentry-basemap import - data --name water_polygons < /dev/null
arpentry-basemap import - data --name simplified_water_polygons < /dev/null
arpentry-basemap import - data --name icesheet_polygons < /dev/null
```

**3. Trace the relief**, or stand empty archives in for it. `serve` and `export` refuse to
start without the two archives. An export of a corner the quickstart's data does not reach
writes an archive with no tile:

```sh
arpentry import ../arpentry-osm/tests/data/sample.osm.pbf /tmp/arpentry-empty
for relief in terrain bathymetry; do
    arpentry export ../../docs/quickstart/map.json /tmp/arpentry-empty data/$relief.pmtiles \
        --bbox 100,50,101,51
done
```

**4. Derive, then serve or export:**

```sh
arpentry-basemap derive map/map.js data                 # the recipes and the chains, where stale
arpentry-basemap serve map/map.js data --watch          # http://localhost:9000
arpentry-basemap export map/map.js data basemap.pmtiles --bbox 5.9,45.8,10.5,47.9
```

`--bbox` is west, south, east, north. The rest of what the commands do:

```sh
arpentry-basemap compile map/map.js style               # or tileset, tilejson, chains
arpentry info data/osm.areas                            # a collection's header
arpentry cat data/landuse --bbox 6.5,46.5,6.7,46.6      # as GeoJSON, one feature per line
```

The gazetteer the map is searched by comes from the same data ([search.md](search.md)), and the
routing archives from the same extract ([routing.md](routing.md)):

```sh
arpentry-basemap derive map/map.js data places
arpentry index data/places region.gazetteer
# or, for the landmarks to be found by name from anywhere, from Wikidata's dump of 156 GB:
arpentry landmarks latest-all.json.gz data
arpentry index data/places region.gazetteer --landmarks data/landmarks
# or into an archive there already is, whose places are no longer at hand:
arpentry index region.gazetteer region-2.gazetteer --landmarks data/landmarks
arpentry route build region.osm.pbf data/routing
arpentry route serve data/routing                       # http://127.0.0.1:8090
```

`route serve` draws its lines over the tiles of `tiles.arpentry.com`.

## The document

A map document is JSON, or -- as the Java project reads one -- a JavaScript module whose default
export is that JSON: a path ending in `.js` is evaluated by `arpentry-script`, an embedded
QuickJS, with the process environment as its global `env`, and `serve --watch` reloads when any
module it imports changes. The basemap's is `map/map.js`: the Java project's basemap carried
over as its modules, one per layer, and the palettes they share, with each layer's queries
naming collections instead of database views. `ARPENTRY_THEME=night` draws it in another
palette.

## The two flavors

The basemap comes in two flavors, each one source read whole, chosen by `ARPENTRY_FLAVOR` for
the recipes and the document alike.

**`openstreetmap`**, which it is when the variable is unset, is drawn from OpenStreetMap and
nothing else on the land: what is on the map is what is mapped there.

**`overture`** is drawn from what [Overture Maps](https://overturemaps.org/) publishes --
OpenStreetMap's roads and ground, with the buildings traced from imagery beside the mapped
ones -- over Overture's land cover at the small scales and under the canopy described below,
neither of which the first flavor draws. `scripts/overture/fetch.sh`, which needs DuckDB, reads
the part of a release that meets a box into one GeoParquet file per type, and

```sh
arpentry-basemap import <directory> data --overture
```

reads those into `overture.points`, `overture.lines` and `overture.areas`, each feature with
what Overture says of it flattened into tags, and a segment cut where what is said of it
changes, since Overture says a bridge, a tunnel or a one-way stretch of a road for a part of
the segment it is on. Three recipes then tag them as OpenStreetMap tags the same things
(`crates/arpentry-basemap/src/overture.rs`), so every other recipe and every layer is the same
for both flavors. Its buildings are numbered by the address standing in each, the addresses
being a theme of their own.

What Overture does not say stays unsaid. It draws no border below the county. It does not say
which tracks of a railway are sidings, so the small scales draw its railways as a network, a
yard's tracks once with the line through it, and from zoom 13 a yard is drawn as the main line
beside it. Its places are business listings, of which the map draws those it is confident of
and has an icon for.

## What the OpenStreetMap import does not write

**The ocean** is drawn from the
[water polygons](https://osmdata.openstreetmap.de/data/water-polygons.html) of
osmdata.openstreetmap.de, the coastline assembled into polygons and split into a grid, which
the import does not do itself: `arpentry-basemap import water_polygons.shp data` and the same
for `simplified_water_polygons.shp` read the two shapefiles into `water_polygons` and
`simplified_water_polygons`. A recipe tags the first as the `ocean` the document reads, the way
the Java basemap's `ocean.sql` does over its imported tables, and another makes the second into
`ocean.simplified`, the sea below zoom 10 as a level per zoom, each simplified to a pixel at its
zoom and cut into pieces a few tiles across (`crates/arpentry-basemap/src/ocean.rs`).

**The ice of Antarctica** is the same site's `icesheet_polygons.shp`, imported the same way.

**The land cover** drawn below zoom 6, in the Overture flavor, is the small scales' band of
Overture's `land_cover`, which is imported with Overture's other types and kept by the
`landcover` recipe. Without it and the ice, Antarctica and the small scales are bare land. The
OpenStreetMap flavor draws Antarctica's ice from zoom 0, having no land cover to draw it below
zoom 6.

**The trees outside the woods**, in gardens, streets and hedgerows, are, in the Overture flavor,
the canopy of 3 m and more of Meta and WRI's canopy height map, traced into areas.
`scripts/canopy.sh <west> <south> <east> <north> canopy` fetches the map's files over an area
and `arpentry-basemap import canopy data --name canopy_height --at-least 3` reads them; without
them a tree is drawn where OpenStreetMap has one.

**The relief** is archives traced by `arpentry-relief` ([porting.md](porting.md)) and found in
the data directory as `data/terrain.pmtiles` and `data/bathymetry.pmtiles`, as `map/config.js`
names them. The land comes from an archive of Terrarium tiles such as
[Mapterhorn's](https://mapterhorn.com/), of which `pmtiles extract --bbox` takes a region over
HTTP ([routing.md](routing.md) §11 has the command); the sea floor from GEBCO's grid, made into
such an archive ([planet.md](planet.md)). A relief is traced only as deep as its elevation
carries detail, so past that zoom its tiles are stretched to fill the ones below them, the way
a reader overzooms a source that stops early -- it cannot do that here, because the relief
arrives inside the map's own tiles. Stretching multiplies the tiles an export covers by four per
level, so `export` takes a `--bbox` to write a corner of the world.

## The world

[planet.md](planet.md) builds the archives of the whole world -- the tiles, the gazetteer, the
items and the routing -- on one large server with these commands, from the scripts of
`scripts/planet`: one copies this tree there, one prepares the server, one runs the build where
it stopped, one puts what it built in the bucket, and one removes all of it afterwards.
[distributed.md](distributed.md) specifies how the same archive would be built on many machines
that share a bucket, writing for any area the same bytes these commands write for it.
