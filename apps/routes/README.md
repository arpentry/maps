# routes

How to get across the map: the `arpentry-worker` crate deployed as a Worker with
`SERVICE = "routes"`, answering the fastest route between two points, through any stops
between, the tours of a fleet, and the circuit that covers a region's roads, for a car.
The same crate is deployed again as `apps/tiles` and `apps/places`. Its source is under
`crates/arpentry-worker`, and the router it runs is `crates/arpentry-routing`;
`docs/routing.md` is the design.

| Path | Answered by |
| --- | --- |
| `/routes.json` | where to ask each profile for a route, under its archive's current generation |
| `/{generation}/{profile}?from=lon,lat&via=lon,lat&to=lon,lat` | the fastest route, through each `via` in order, as a GeoJSON feature |
| `POST /{generation}/{profile}/tours` | the tours of a fleet for the jobs posted, planned over the profile's roads; see *Tours* |
| `/{generation}/{profile}/circuit?geometry=…&variant=…&classes=…&start=…` | the circuit that covers every road of a region and comes back, as a GeoJSON feature; [`docs/circuits.md`](../../docs/circuits.md) has the parameters and the limits |

Nothing here is a file: a path that is not one of these routes is a 404. Every answer
carries `Access-Control-Allow-Origin: *`, for a page on any host.

Every route reads an API key, as `?key=` ([`docs/api-keys.md`](../../docs/api-keys.md)), which a
request needs only where `API_KEYS` in `wrangler.toml` is `enforce`. The examples below ask
`routes.arpentry.com`, which answers without one; ask your own the same way.

## The archives

`arpentry route build` writes one archive per profile, `car.routing`, `bike.routing` and
`foot.routing`. The Worker serves the car's alone (`PROFILE` in
`crates/arpentry-worker/src/route.rs`): the other two are each as large again to keep in
the bucket, so they are neither uploaded nor read, a path naming one is a 404, and
`--profiles car` spares building them. The car's goes in the bucket as `ROUTING_KEY`, the
whole key. `scripts/upload.sh` reads the profile from the archive's header, writes a car's
under that key or the one `--name` gives, and refuses another's. An archive of Switzerland:

```sh
cargo run --release -p arpentry-cli -- route build --profiles car \
    --elevation data/mapterhorn-switzerland.pmtiles \
    data/switzerland-latest.osm.pbf data/routing
scripts/upload.sh data/routing/car.routing
```

Without the archive in the bucket, `/routes.json` answers with a 503 that names the key.
`/routes.json` only finds the archive; an isolate opens it when a route is first asked.

`ROUTING_KEY` is `map.routing`, of whichever region the archive put there covers;
`scripts/planet` builds the planet's (`docs/planet.md`). The key says nothing of the
archive's format version, which only the reader deployed with it reads. So an archive of a
new version does not replace the object in place: upload it under another key
(`scripts/upload.sh --key`), then deploy the Worker with `ROUTING_KEY` naming that key.
The Worker running meanwhile keeps reading the archive it can, and the old one can be
deleted once the new Worker is live.

## A route

```sh
ROUTE=$(curl -s https://routes.arpentry.com/routes.json | jq -r '.car.route' | sed 's/{.*//')
curl -s "$ROUTE?from=7.9884,46.3167&to=8.0322,46.2502" | jq .properties
```

The feature's line has a third coordinate where the archive knows the ground, in metres.
Its properties are the `profile`, the `time` in milliseconds, the `distance`, `ascent` and
`descent` in metres, its `legs`, and what the route cost to find: the `rounds` of reads it waited for,
the `waves` those reads went out in, six at a time, the `reads` and `bytes` they held, and
the `hits` it found already in the isolate. A 404
says that one of the points is far from a road the profile may take, or that no road joins
two in a row; under a generation that is permanent, and kept at the edge like a route.

A route may make up to 8 stops between its ends, each a `via` in the order it makes them
(`MOST_VIA` in `crates/arpentry-worker/src/route.rs`); more, or one that is not a place, is
a 400. Each leg is the fastest between its two stops, found one after the other so that a
route holds one leg's blocks at a time. `legs` has one entry per stop after the first: its
`time`, its `distance`, and `end`, the index of the coordinate it ends on and the next one
starts from.

```sh
curl -s "$ROUTE?from=6.6323,46.5197&via=6.6853,46.5034&via=6.7814,46.4934&to=6.8419,46.4628" |
    jq -c .properties.legs
```

An isolate keeps each archive it opened -- its top, about 9 MB, set by `route build --top`
-- and what its last routes read, blocks, tiles and pages, within some 4 MB (`Router` in
`crates/arpentry-routing/src/router.rs`). A route holds the blocks of its corridor one at a
time while it unpacks them, a few MB however long it is. Routes between points far apart
rarely share blocks, so a route is mostly as costly as the reads it makes; the edge caches
whole routes, not blocks.

## Tours

A problem of tours is posted as JSON: vehicles with a start, and optionally an end, a shift,
a capacity, skills, costs and a count; jobs with a location, and optionally a duration, a
window, a delivery, a pickup and skills; and shipments carried from one stop to another.
`crates/arpentry-vrp/src/json.rs` has the format. The Worker measures the time between every
pair of the problem's places off the archive (`Router::matrix`), runs `arpentry_vrp`'s ruin
and recreate for up to 2,000 iterations, and answers each tour's stops with their times, the
jobs left undone, and what the matrix read. A problem may name the tours to start from
(`initial`); with `"iterations": 0` they are timed as given, the jobs they leave out
inserted where they cost least. `docs/tours.md` has the design and the numbers.

```sh
TOURS=$(curl -s https://routes.arpentry.com/routes.json | jq -r '.car.tours')
curl -s -X POST "$TOURS" -H 'Content-Type: application/json' -d '{
  "vehicles": [{ "id": "van", "start": [6.6323, 46.5197], "count": 2, "capacity": [2] }],
  "jobs": [{ "id": "a", "location": [6.6262, 46.5089], "delivery": [1] },
           { "id": "b", "location": [6.6418, 46.5229], "delivery": [1] },
           { "id": "c", "location": [6.5960, 46.5240], "delivery": [1] }] }' | jq .
```

A problem names at most 200 distinct places. Within a city they cost the matrix four rounds
and a few reads, since nearby points share blocks. Spread over a country, each reads a
leaf of its own and the pieces above it: 510 reads in 90 waves for 200 places over France,
measured on the planet's archives of version 7 (`docs/routing.md` §12). The answer is not
cached, since a problem is a body and not a URL; a malformed one is a 400 that says what
is wrong.

## Develop

```sh
(cd apps/routes && npx wrangler r2 object put maps/map.routing \
    --file ../../data/routing/car.routing --local)
npm run dev -w apps/routes
```

`wrangler dev` on port 8790, the origin the page's dev server asks for routes.
The archives come from the local bucket in `.wrangler/`.
`wrangler r2 object put` refuses a file over 300 MiB, which the car's archive of
Switzerland is not.

## Deploy

```sh
npm run deploy -w apps/routes
```

The Worker answers at an address of your account's on `workers.dev`, asks for no API key, and
reads the bucket `maps`; [`docs/deploying.md`](../../docs/deploying.md) says how to change each.
