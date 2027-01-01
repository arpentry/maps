# Deploying

How to serve the archives this repository builds from Cloudflare: the tiles, the places and the
routes, three Workers made from one crate. The configurations in this tree name nobody's account:
deployed as they are, the Workers answer on your own `workers.dev` address.

## The Workers

| App | Worker | What it answers |
| --- | --- | --- |
| [`apps/tiles`](../apps/tiles/README.md) | `maps-tiles` | the map as it is drawn: the tiles off R2, and the styles, sprites and glyphs |
| [`apps/places`](../apps/places/README.md) | `maps-places` | what is on the map: search, Wikidata items, what is around a point, and `/where` |
| [`apps/routes`](../apps/routes/README.md) | `maps-routes` | how to get across it: road routes for a car, the tours of a fleet, and the circuits that cover a region's roads |

They are `crates/arpentry-worker` deployed three times, its `SERVICE` variable saying which; each
answers its own routes and a 404 for the others'. Each allows any origin to read it. None has an
account or a session of its own ([api-keys.md](api-keys.md) says whom they let in). They read
archives from one R2 bucket, which `scripts/upload.sh` puts each archive in, under the key the
Worker that reads it names.

The map drawn is the Overture flavor of the map's document
(`crates/arpentry-basemap/map/flavor.js`), which the tiles' build compiles the styles for. Routes
are for a car alone: the bike's and the walker's archives are each as large again to keep, so the
routes Worker neither reads nor serves them (`PROFILE` in `crates/arpentry-worker/src/route.rs`).

This repository's CI checks and deploys nothing. The services behind `www.arpentry.com` are
deployed from a repository of their own, which takes this one at a commit, has Wrangler
configurations of its own, and adds to the places some routes that are not here.

## Deploying your own

It takes a Cloudflare account and archives of your own: the archives behind `arpentry.com` are
not published. Nothing below was tried on a second account; it is what the configurations and the
code read.

You need not deploy all three. The tiles alone draw a map for any MapLibre page, and the places
and the routes each stand alone beside them.

### 1. Make the archives

`arpentry-basemap export`, `arpentry index`, `arpentry wikidata` and `arpentry route build`
write them, for a region or for the world ([basemap.md](basemap.md), [search.md](search.md),
[wikidata.md](wikidata.md), [routing.md](routing.md), [planet.md](planet.md)). The styles the
tiles deploy are compiled for the Overture flavor (`apps/tiles/scripts/style.mjs`), so
export that flavor, or change the flavor there.

### 2. Make the bucket

```sh
npm ci
npx wrangler login
npx wrangler r2 bucket create maps
```

### 3. Change what you want changed

Nothing has to be. Each setting is in the `wrangler.toml` of `apps/tiles`, `apps/places` or
`apps/routes`:

| What | Now | To change it |
| --- | --- | --- |
| R2 bucket | `maps` | `bucket_name`, in all three |
| The archives' keys | `map.pmtiles`, `map.gazetteer`, `map.items`, `map.routing` | `ARCHIVE_KEY` in `apps/tiles`; `SEARCH_KEY` and `ITEMS_KEY` in `apps/places`; `ROUTING_KEY` in `apps/routes`. Remove the line of an archive you do not have, and its routes answer with a 503 |
| Who Wikimedia is told is asking | the host the places answer at | `CONTACT` in `apps/places`: a page's URL or a mail address |
| Host | `<name>.<your subdomain>.workers.dev` | a `[[routes]]` table, below |
| API keys | `off`: nobody needs one | `API_KEYS`, `PAGE_ORIGIN` and a `KEYS` namespace, below |

**A host of your own**, on a domain whose zone is on the account. `workers_dev = false` then stops
the Worker answering at the other address too.

```toml
[[routes]]
pattern = "tiles.example.com"
custom_domain = true
```

**API keys** ([api-keys.md](api-keys.md)). `npx wrangler kv namespace create KEYS` prints the id.
Start with `report`, which refuses no one and logs who would be.

```toml
[[kv_namespaces]]
binding = "KEYS"
id = "<the id>"

[vars]                                     # in the table that is there
API_KEYS = "report"
PAGE_ORIGIN = "https://www.example.com"   # a page of yours, which needs no key
```

To leave this tree as it is, keep the three configurations in a directory of your own instead,
each in a `tiles`, a `places` and a `routes`, with `main`, the build's command and the tiles'
`directory` pointing back here. `scripts/upload.sh` reads them there when `ARPENTRY_APPS` names
the directory.

### 4. Put the data in place

```sh
R2_ACCESS_KEY_ID=... R2_SECRET_ACCESS_KEY=... scripts/upload.sh <archive>
```

`scripts/upload.sh` reads the bucket and the key from the same configurations, needs `rclone`,
and says in its header how to make the two R2 credentials. An archive goes up before the deploy
that names it.

### 5. Deploy

```sh
npm run deploy -w apps/tiles
npm run deploy -w apps/places
npm run deploy -w apps/routes
```

Each runs `crates/arpentry-worker/package.sh`, which compiles the crate to wasm and needs the
packager ([the Worker's README](../crates/arpentry-worker/README.md)); with `CI=true` it installs
it.

A map you publish owes the credits its data asks for: [data.md](data.md).

## A Worker of your own on this one

A Worker with more routes can stand on the crate rather than fork it. Depend on
`arpentry-worker` with `default-features = false`, which leaves out its entry point; answer your
routes, and hand every other request to `serve::handle`. `admission`, `serve::Gazetteer` and
`about` are what such a route needs to let a request in, search the map and read its articles, and
`serve::Kept` is how an isolate holds one more archive. `scripts/upload.sh --key` uploads that
archive, whatever it is.
`crates/arpentry-worker/package.sh <your crate>` packages it.
