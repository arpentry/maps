# places

What is on the map: the `arpentry-worker` crate deployed as a Worker with
`SERVICE = "places"`, answering search, what was clicked, what Wikidata says of the items
the places link to, what is around a point or in an area, and roughly where the reader is.
The same crate is deployed again as `apps/tiles`, which draws the map these places are on,
and as `apps/routes`. Its source is under `crates/arpentry-worker`; only its deployments
live here and there.

A place names the `feature` the tiles draw it as, so the map can select what a search
found. That holds across the two hosts because the gazetteer and the tile archive are made
by the same pipeline run; upload them together.

| Path | Answered by |
| --- | --- |
| `/search.json` | where to ask the gazetteer, under its current generation |
| `/{generation}/search?q=…` | an answer to what a reader is typing |
| `/{generation}/here?lon=…&lat=…&z=…` | what was clicked: the point of interest nearest where a reader clicked |
| `/items.json` | where to ask for the items the places link to, under their current generation |
| `/{generation}/items/Q{n}.json` | what Wikidata says of an item |
| `/{generation}/items/Q{n}/{role}/{width}` | one of its pictures, fetched from Commons and kept at the edge |
| `/{generation}/around?lon=…&lat=…&radius=…` | what is around a point -- the places, their items, and then their Wikipedia articles in full, streamed as each arrives (`docs/wikidata.md` §11) |
| `/{generation}/within?bbox=…` | the same of what is in an area, the most prominent first |
| `/where` | roughly where the reader is, from the edge's view of the connection, and the address it comes from |

Nothing here is a file: a path that is not one of these routes, the tiles' included, is a
404. Every answer carries `Access-Control-Allow-Origin: *`, for a page on any host.

Every route reads an API key, as `?key=`
([`docs/api-keys.md`](../../docs/api-keys.md)), which a request needs only where `API_KEYS` in
`wrangler.toml` is `enforce`.

## Develop

```sh
npm run dev -w apps/places
```

`wrangler dev` on port 8788, the origin the page's dev server asks what is on the map.
`--local-upstream` makes the Worker see its requests at that
origin, so the URLs it writes into `search.json` and `items.json` lead back to it. The
archives come from the local bucket in `.wrangler/`, which `wrangler r2 object put --local`
fills.

## Deploy

```sh
npm run deploy -w apps/places
```

The Worker answers at an address of your account's on `workers.dev`, asks for no API key, and
reads the bucket `maps`; [`docs/deploying.md`](../../docs/deploying.md) says how to change each.
Articles and pictures are fetched from Wikipedia and Wikimedia Commons, which ask who is asking:
name a page or a mail address of yours in `CONTACT`.

`apps/tiles/README.md` has how the archives are made and uploaded.
