# Letting requests in

How the tiles, the places and the routes decide whom they answer: an API key for a customer's
map, a reader's token for what is not open to everyone. The services only check. Making keys
and signing tokens is the work of whoever runs an API beside them, as `www.arpentry.com` does
with one that is not in this repository; the formats below are all such an API has to write.

Both are optional. A deployment with no `API_KEYS` variable reads no key, and no route of the three
services asks for a token: a Worker built on them may.

## API keys

A key is a random string, `pk_` or `sk_` and 32 characters of base62, carried as `?key=` on
every request, as MapTiler's are. It means nothing on its own: what it grants is a record in
KV, which can be changed or deleted without changing the key.

| Kind | For | What the services check |
| --- | --- | --- |
| `pk_` with origins | a site | that `Origin` (or, failing that, `Referer`) is one of the key's origins; `https://*.example.com` for any subdomain |
| `pk_` without origins | a mobile app | nothing but the key |
| `sk_` | a customer's server | that the request comes from no browser: no `Origin` |
| no key | your own page | that `Origin` (or `Referer`) is the service's `PAGE_ORIGIN` |

A page of your own needs no key. The check of its origin is the one a `pk_` limited to it would
make, and stops another site's page from using the services.

`crates/arpentry-worker/src/api_key.rs` says what a key looks like and what a grant allows, and
`admission.rs` beside it reads the grant and lets the request in, or refuses it before the
cache or an archive is touched. Each service's `wrangler.toml` sets `API_KEYS`: `off`, `report`
(log who would be refused, refuse no one) or `enforce`. It is `off` in this tree. The other two
need a KV namespace bound as `KEYS`, and `PAGE_ORIGIN` where a page of your own asks without a key
([deploying.md](deploying.md)).

**Cost.** A request pays a SHA-256 and a lookup in the isolate's memory. KV is read once per
isolate per key per minute, behind the answer once the isolate has read it the first time,
so only an isolate's first request for a key waits on it. A change or a revocation reaches
every service within about two minutes.

**The edge cache** keeps every answer under its URL without the key, so all customers share
one copy of a tile. The exception is a tile description, which names the key in its tile
URL and is kept with it.

**A map follows the key by itself.** A style asked for with `?key=` comes back with its
sources, sprites and glyphs as absolute URLs carrying the key; `/tiles.json?key=` redirects
to the current description with the key; the description's tile URL carries it. A customer
hands MapLibre one URL:

```js
new maplibregl.Map({container: 'map', style: 'https://tiles.arpentry.com/style.json?key=pk_…'});
```

The places and the routes are asked directly, so a client adds `?key=` to each request.

### Granting one

A grant is a JSON object in the namespace the services bind as `KEYS`, under the SHA-256 of the
key in lowercase hex, so that whoever reads KV holds no key that works:

| Field | |
| --- | --- |
| `id` | what the logs name the key by |
| `account` | whose it is |
| `kind` | `pk` or `sk`, which must be the key's prefix |
| `origins` | the origins a `pk` may be used from, each `scheme://host[:port]`; left out or empty is anywhere |

```sh
KEY=pk_$(openssl rand -hex 16)
npx wrangler kv key put --remote --namespace-id <id> "$(printf %s "$KEY" | shasum -a 256 | cut -d' ' -f1)" \
    '{"id": "1", "account": "me", "kind": "pk", "origins": ["https://example.com"]}'
echo "$KEY"
```

Deleting the record revokes the key.

### What a key does not stop

A publishable key is public wherever it is used. An origin check stops **another site's
page** from using it, because a browser does not let a page lie about its `Origin`. It does
not stop a script, which sends any `Origin` it likes. Mapbox's URL restrictions and
MapTiler's allowed origins have the same limit. What bounds the damage is a limit per key,
which is not built: nothing here counts a key's requests.

A mobile app sends no `Origin`, so its key can have no origins, and anyone who unpacks the
app holds a key that works from anywhere.

## Readers' tokens

A route can ask for a reader and not only a customer. None here does; a Worker built on this one
([deploying.md](deploying.md)) asks with `admission::gate` for a route of its own. Such a request
carries `Authorization: Bearer <token>`, and is refused with a `401` without one.

A token is a JWT signed with Ed25519: the header `{"alg":"EdDSA"}`, and these claims:

| Claim | |
| --- | --- |
| `sub` | the reader's account |
| `role` | who the reader is to the service; opens nothing here |
| `features` | what is open to them, by name: `["beta"]` |
| `exp` | when it expires, in seconds since the epoch |

The Worker verifies it on its own, with the public key in its `AUTH_PUBLIC_KEY` secret: the 32
bytes in unpadded base64url, which is the `x` of the key's JWK. It holds nothing that could sign
one, and asks no one. So a token lasts until it expires; a new key pair revokes every token at
once. `crates/arpentry-worker/src/token.rs` has the check.
