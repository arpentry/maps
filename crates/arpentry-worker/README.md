# arpentry-worker

A Cloudflare Worker that serves an Arpentry map off R2: the tiles of an exported archive at
every zoom -- as stored up to the archive's deepest zoom, and cut out of the deepest tiles
below it, down to `MAX_ZOOM` -- the gazetteer the map is searched by name through, what
Wikidata says of its places, and road routes. See
[`docs/serving.md`](../../docs/serving.md), [`docs/search.md`](../../docs/search.md),
[`docs/wikidata.md`](../../docs/wikidata.md) and [`docs/routing.md`](../../docs/routing.md)
for the designs.

Each is a separate object in one bucket, with a generation of its own, read through the same
ranged gets. An isolate opens an object only when a request asks for it, and a deployment
that names no key for one answers its way in with a 503.

## Build

The Worker is the `arpentry-pipeline` renderer compiled to wasm. It needs the target and the
packager once:

```sh
rustup target add wasm32-unknown-unknown
cargo install worker-build --locked --version <the `worker` crate's, in Cargo.lock>
```

`package.sh` is what the deployments run: `worker-build --release` from this directory,
which writes the wasm and its shim under `build/`, with what it needs installed first on a
build machine (`CI=true`). It reads the packager's version from `Cargo.lock`
and refuses one of another version, which would write a shim for a different `worker`;
after a bump of the crate it says what to install.
`cargo check -p arpentry-worker --target wasm32-unknown-unknown` checks the Worker without
packaging it. On any other target the crate is its routes and their tests.

## Deploying

This crate is the Worker's source, not its deployment. It is deployed three times, as the
three services of `Service`: `apps/tiles`, which answers the tile routes and serves the
styles, sprites and glyphs beside them; `apps/places`, which answers search, items and the
rest; and `apps/routes`, which answers road routes off the routing archives. Each answers the
others' routes with a 404. Their `wrangler.toml`s live there; see
[`apps/tiles`](../../apps/tiles/README.md), [`apps/places`](../../apps/places/README.md) and
[`apps/routes`](../../apps/routes/README.md). `scripts/upload.sh`, at the root of the tree,
puts the archives in the bucket. To deploy the three to an account of your own, or to build a
Worker on this one, see [`docs/deploying.md`](../../docs/deploying.md).

## Routes

| Route | Answer |
| --- | --- |
| `/tiles.json` | A redirect to the tile archive's current generation. |
| `/{generation}/tiles.json` | The archive's tile description, with the tile URL pointed at the Worker and `maxzoom` raised to `MAX_ZOOM`. |
| `/{generation}/{z}/{x}/{y}.mvt` | The tile, gzipped as the archive gzips its own. An empty 200 where there is nothing. |
| `/search.json` | Where to ask the gazetteer, under its current generation. |
| `/{generation}/search?q=…&lon=…&lat=…&z=…&at=…&limit=…` | What a reader is typing, answered in degrees. |
| `/where` | Roughly where the reader is, from the edge's own view of the connection. |
| `/routes.json` | Where to ask each profile for a route, under its routing archive's current generation. |
| `/{generation}/{profile}?from=lon,lat&via=lon,lat&to=lon,lat` | The fastest route for `car`, the one profile served (`PROFILE` in `src/route.rs`), through each `via` in order, as a GeoJSON feature. |
| `POST /{generation}/{profile}/tours` | The tours of a fleet for the jobs the body asks for, planned over that profile's roads (`docs/tours.md`). Never cached. |
| `/{generation}/{profile}/circuit?geometry=…&variant=…&classes=…&start=…` | The circuit that covers every road of a region and comes back, as a GeoJSON feature (`docs/circuits.md`). |

The places answer more than the two above: what was clicked, Wikidata's items, and what is
around a point or in an area. `apps/places/README.md` lists them.

A posted body over 256 KB is a 413.

A path that is none of these is a 404, or on the tiles a file of the map's (its styles,
sprites and glyphs); so is any other generation. The answers above, but for the ways in, the
tours and `/where`, carry `Cache-Control: public, max-age=31536000, immutable` and are put in
the edge cache. The ways in carry `no-store`, because they are what changes when an archive
does, and so does `/where`, because it is the one answer here that is about whoever asked.

Every route but the map's files reads an API key, as `?key=`. The deployments' `API_KEYS` is
`report`: a request without a key that works is logged and answered all the same. `enforce`
would refuse it, unless it comes from the page's origin
([`docs/api-keys.md`](../../docs/api-keys.md)).

## Searching

A search box fetches `/search.json` once to learn the generation, then asks
`/{generation}/search` on every keystroke:

```json
{ "query": "genf",
  "answers": [
    { "name": "Genève", "names": ["Genève", "Genf", "Ginevra"], "locality": "Genève",
      "kind": "place", "lon": 6.1466, "lat": 46.2017, "feature": 158529, "score": 3.4 }
  ] }
```

Each answer also carries its `prominence` and its `details`: its address, its hours, its
website, whatever the gazetteer has of it. `feature` is the identifier of the feature the tiles draw, so the map can select it or fly
to it without a second lookup. Every parameter but `q` has a default; a query with no
viewport is the widest net there is, answered with whatever is prominent enough to mean
from anywhere.

**`lon`/`lat` and `at` are two different points.** The first is where the map is looking,
the second where the reader is, and a reader in Lausanne looking at Tokyo has both. The
gazetteer answers from whichever of the two the reader is nearer to being -- their own
point while it is still on the screen, the map's centre once they have panned away -- which
is what answers `pizza` typed from a map zoomed out to a country with pizzerias near the
reader rather than near the middle of the country. `docs/search.md` §6 has the rule.

`at` is a parameter rather than something read off the connection here, so that an answer
stays a function of its URL and the edge may cache it at all. `/where` is where a page gets
the guess to send: `request.cf`'s coordinates, never stored, called once per browser. It is
an ISP egress, so it is a city on a good day and another country through a VPN; both are
survivable, because a reader nowhere near what they are looking at is simply not the
anchor.

**The edge cache does far less for search than for tiles.** A tile URL repeats across
readers; a search URL is one per keystroke per query string, so the hit rate is low by
construction. What carries search instead is the isolate: the gazetteer is opened once per
isolate and keeps the shards a viewport opened, so the second letter of a word costs no
read at all.
