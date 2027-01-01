# tiles

The map as it is drawn: the `arpentry-worker` crate deployed as a Worker with
`SERVICE = "tiles"`, serving the tiles of the archive on R2 and the styles, sprites and
glyphs that draw them. The same crate is deployed again as `apps/places` and
`apps/routes`. Its source is under `crates/arpentry-worker`; only its deployments live
here and there.

Everything here is public and the same for every reader, so every answer carries
`Access-Control-Allow-Origin: *`: any MapLibre client can be pointed at its `/style.json`, from
a page on any host. A request needs an API key, as `?key=`, only where `API_KEYS` in
`wrangler.toml` is `enforce` ([`docs/api-keys.md`](../../docs/api-keys.md)).

The style draws the world as a globe below zoom 5 and as Web Mercator from zoom 6 (the
`projection` of the map document). MapLibre leaves what is around the globe transparent, so
the background of the element a map is drawn in is the space around it: the page's is
`#0a0a0a`.

| Path | Answered by |
| --- | --- |
| `/style.json`, `/style.{theme}.json` | the basemap document, in its Overture flavor, compiled to a MapLibre style, one per theme; `/style.json` is the theme the page opens in |
| `/themes.json` | the themes the page offers, and the style of each |
| `/assets/icons/…`, `/assets/fonts/…` | the sprites and glyphs the style names |
| `/tiles.json` | a redirect to the archive's current generation |
| `/{generation}/tiles.json` | the archive's tile description |
| `/{generation}/{z}/{x}/{y}.mvt` | a tile |

The first three are files in `dist`, which `asset` in `serve.rs` asks the `ASSETS` binding
for, a style's paths made URLs on this host as it is served; anything else is a 404, the
places' routes included.

## Build

`npm run build -w apps/tiles` makes `dist`, which holds what cannot be committed:

- **a style per theme**, compiled from `crates/arpentry-basemap/map/map.js` by
  `arpentry-basemap compile`, so the site's style and the one `arpentry-basemap serve` hands
  a local viewer come out of the same code. A theme is chosen when the map's modules are
  evaluated, through `ARPENTRY_THEME`, so a themed style is the map evaluated in that
  palette and compiled the same way, never a style edited afterwards. The map's own palette
  is a theme too, `openstreetmap`, and the page opens in `day`, which is the one served as
  `/style.json`. The themes offered are listed in `scripts/style.mjs`; `themes.json`
  names what came out, and the page's selector offers what it names.
- **`dist/assets`**, the sprites and the glyphs, copied from
  `crates/arpentry-basemap/map/assets`, where `arpentry-basemap serve` also answers them
  from; see the map's README before pointing this at an archive that covers more.


## Develop

```sh
npm run dev -w apps/tiles
```

`wrangler dev` on port 8787, the origin the page's dev server draws the map from.
`--local-upstream` makes the Worker see its requests at that
origin rather than at the route's, so the URLs it writes into a TileJSON lead back to it
rather than to production.

## Deploy

```sh
npm run deploy -w apps/tiles
```

That runs the build in `wrangler.toml`: `worker-build` over `crates/arpentry-worker`, then
the build above.

The Worker answers at an address of your account's on `workers.dev`, asks for no API key, and
reads the bucket `maps`; [`docs/deploying.md`](../../docs/deploying.md) says how to change each.

## The archives

Objects in one bucket, which every deployment of the Worker binds: the tiles, read here;
the gazetteer the map is searched by name through and the items its places link to, read
by `apps/places`; and the routing archive, read by `apps/routes`. `scripts/upload.sh` puts
any of them there. `scripts/planet` builds the planet's, drawn from what Overture Maps
publishes, and [`docs/planet.md`](../../docs/planet.md) describes the build. A smaller map
is made by the same commands from the root of the tree, once `data` holds what they read:
`scripts/overture/fetch.sh` reads the part of a release that meets a box,
`arpentry-basemap import <directory> data --overture` imports it, and the `import` and
`relief` stages of `scripts/planet/run.sh` have the other sources. The document looks for
its relief in `crates/arpentry-basemap/data`, a link to `data`. The commands run in the
Overture flavor because the styles above are compiled for it, and ask for layers the other
flavor's tiles do not carry:

```sh
npx wrangler r2 bucket create maps
export ARPENTRY_FLAVOR=overture R2_ACCESS_KEY_ID=... R2_SECRET_ACCESS_KEY=...
MAP=crates/arpentry-basemap/map/map.js

# The recipes: what the tiles read, and the places the gazetteer is built from.
arpentry-basemap derive $MAP data

# The tiles.
arpentry-basemap export $MAP data data/switzerland.pmtiles
scripts/upload.sh data/switzerland.pmtiles

# The gazetteer: the places and, in this flavor, the addresses.
arpentry-basemap index data/places data/places.address data/switzerland.gazetteer
scripts/upload.sh data/switzerland.gazetteer
```

An archive goes under the key its Worker names, `map.pmtiles` and `map.gazetteer`, and
replaces what is served. `--name switzerland` uploads them beside it instead, as
`switzerland.pmtiles` and `switzerland.gazetteer`, which are served once `ARCHIVE_KEY` and
`SEARCH_KEY` name them.

And the items the places link to, built from the Wikidata and Commons dumps
(`docs/wikidata.md` has why dumps and which):

```sh
arpentry wikidata data/places data/switzerland.items \
    --wikidata latest-all.json.gz --commons latest-mediainfo.json.gz \
    --link-targets commonswiki-latest-linktarget.sql.gz \
    --category-links commonswiki-latest-categorylinks.sql.gz
scripts/upload.sh data/switzerland.items
```

Each has a generation of its own -- its object's tag -- so replacing one leaves the others'
URLs alone. Dropping `SEARCH_KEY` from `apps/places/wrangler.toml` serves a map that cannot
be searched, and dropping `ITEMS_KEY` serves cards without what Wikidata says; nothing else
changes.

`scripts/upload.sh` tells the archives apart by their first bytes, and reads the bucket and the key
out of the `wrangler.toml` of the Worker that reads each -- `ARCHIVE_KEY` here, `SEARCH_KEY` and
`ITEMS_KEY` in `apps/places`, `ROUTING_KEY` in `apps/routes` -- so what a Worker binds and what an
upload writes cannot drift apart. It goes over R2's S3 API rather than `wrangler r2 object put`, which refuses a
file over 300 MiB -- an exported archive is bigger. That needs an R2 API token, which is not
the credential `wrangler login` leaves behind; the header of `upload.sh` says where to make
one.

Replacing the object changes its tag, which is the generation every URL carries, so the tiles
cached at the edge under the old one are simply never asked for again, and the page picks the
new one up without being rebuilt: its style names `/tiles.json`, never a generation.
