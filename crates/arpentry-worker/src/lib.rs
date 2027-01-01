//! A Cloudflare Worker that serves the tiles of an archive on R2, at every zoom.
//!
//! The archive is one `export` writes: display tiles up to its deepest zoom, which the
//! Worker passes through as stored, and below that zoom tiles cut out of the deepest ones
//! by [`arpentry_pipeline::AsyncArchive`], so that a map is drawn to zoom 20 from an archive that
//! stops at 14. Every URL carries the archive's generation -- its object tag on R2 -- so a
//! tile is cached at the edge for as long as the archive is, and a new archive is new URLs.
//!
//! | Route | Answer |
//! | --- | --- |
//! | `/{generation}/tiles.json` | The archive's tile description, with the tile URL pointed here. |
//! | `/{generation}/{z}/{x}/{y}.mvt` | The tile, gzipped as the archive gzips its own; an empty body where there is nothing. |
//! | `/search.json` | Where to ask the gazetteer, under the generation that is current. |
//! | `/{generation}/search?q=…&lon=…&lat=…&z=…&at=…` | What a reader is typing, answered in degrees. |
//! | `/{generation}/around?lon=…&lat=…&radius=…` | What is around a point, with what Wikidata and Wikipedia say of it, streamed as it arrives. |
//! | `/{generation}/within?bbox=…` | The same of what is in an area, the most prominent first. |
//! | `/where` | Roughly where the reader is, from the edge's view of the connection. Never cached. |
//! | `/routes.json` | Where to ask the profile served for a route, under the routing archive's current generation. |
//! | `/{generation}/{profile}?from=…&to=…` | The fastest route for the profile served -- a car, and no other for now ([`PROFILE`]) -- as a `GeoJSON` feature. |
//! | `POST /{generation}/{profile}/tours` | The tours of a fleet for the jobs the body asks for, planned over that profile's roads. Never cached. |
//! | `/{generation}/{profile}/circuit?geometry=…&variant=…&classes=…` | The circuit that covers every road of a region, a `GeoJSON` polygon, and comes back, as a `GeoJSON` feature. |
//!
//! Every route but the map's files asks for a customer's API key as `?key=`, which
//! [`api_key`] says the shape and the meaning of, checked before the cache is asked -- but
//! from the page, whose requests come from the deployment's `PAGE_ORIGIN` and need none. The
//! deployment's `API_KEYS` says whether a request without a key that works is refused, only
//! logged, or not checked at all. `docs/api-keys.md` has the design.
//!
//! The gazetteer, the items and the routing archives are further objects in the same
//! bucket, each with a generation of its own. The crate is deployed three times, as the
//! three services of [`Service`]: the tiles, at `tiles.`, which open the tile archive alone;
//! the places, at `places.`, which open the gazetteer and the items; and the routes, at
//! `routes.`, which open a routing archive per profile. A route of another service's is a
//! 404.
//!
//! The runtime, the R2 reader and the handler exist only on `wasm32`. On every other target
//! the crate is the routes and their tests, so that the workspace's checks need no
//! Cloudflare; the `wrangler.toml`s of `apps/tiles`, `apps/places` and `apps/routes` build
//! and deploy the three Workers.
//!
//! A Worker with routes of its own can stand on this one: without the `entry` feature the
//! crate has no entry point, and `serve::handle` answers whatever that Worker does not. What
//! it needs to add a route like these is public: `admission` lets a request in, by its key and,
//! where the route asks for one, its reader's token; `serve::Gazetteer` is the gazetteer as an
//! isolate holds it, and `about` reads the items and the articles of what it finds;
//! `serve::Kept` is how an isolate holds an archive of that Worker's own.

mod api_key;
mod route;
mod token;
mod wikipedia;

#[cfg(target_arch = "wasm32")]
pub mod about;
#[cfg(target_arch = "wasm32")]
pub mod admission;
#[cfg(target_arch = "wasm32")]
mod r2;
#[cfg(target_arch = "wasm32")]
mod routes;
#[cfg(target_arch = "wasm32")]
pub mod serve;

#[cfg(target_arch = "wasm32")]
pub use r2::R2;

pub use api_key::{
    ApiKey, Grant, Kind, Refusal, presented, refusal, refusal_without_key, with_key, without_key,
};
pub use route::{
    Area, Click, Journey, MOST_ENTRIES, MOST_VIA, PROFILE, Route, Selection, Service, Surroundings,
    admitted, asked, bounded, boxed, clicked, generation, is_style, itemsjson, journeyed, restyled,
    route, routesjson, searchjson, surrounded, tile, tilejson,
};
pub use token::{Claims, Feature, public_key, verified};
pub use wikipedia::{Page, Section, Tie, chosen, extract_url, is_edition};
