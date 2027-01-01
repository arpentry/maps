//! What a request names -- its path, and the parameters a search carries -- and what the
//! archive's description says once it is served here.
//!
//! The query's shape is declared once, here: [`searchjson`] advertises the parameters and
//! [`asked`] reads them. They were in two modules to begin with, which is one decision in
//! two places and the reason a parameter could be advertised and never read.

use std::borrow::Cow;

use arpentry_collection::mercator;
use arpentry_pmtiles::TileCoord;
use arpentry_routing::Profile;
use arpentry_search::{Kind, Query, Rect, Viewport};
use arpentry_wikidata::Role;
use serde_json::{Map, Value, json};

use crate::api_key::{self, ApiKey};
use crate::token::{self, Claims, Feature};
use crate::wikipedia;
use ed25519_dalek::VerifyingKey;

/// What a path names. Everything lies under the archive's generation, so that a URL means
/// the same bytes for as long as the archive does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// `/tiles.json`: the way in. It sends the reader on to the current generation's
    /// description, so that a style names a URL that outlives the archive.
    Latest,
    /// `/{generation}/tiles.json`: the tile description.
    TileJson { generation: String },
    /// `/{generation}/{z}/{x}/{y}.mvt`, or `.pbf`, or bare: a tile.
    Tile {
        generation: String,
        coord: TileCoord,
    },
    /// `/search.json`: the way in to the gazetteer, as `/tiles.json` is to the tiles. The
    /// gazetteer is its own object in the bucket, so it has a generation of its own and a
    /// reader has to be told which one is current.
    SearchJson,
    /// `/{generation}/search`: an answer to what a reader is typing.
    Search { generation: String },
    /// `/{generation}/here`: the point of interest nearest where a reader clicked.
    Here { generation: String },
    /// `/{generation}/around`: everything the gazetteer holds around a point, what
    /// Wikidata says of it, and then what Wikipedia does, as it arrives.
    Around { generation: String },
    /// `/{generation}/within`: the same, of everything the gazetteer holds in an area,
    /// the most prominent first.
    Within { generation: String },
    /// `/items.json`: the way in to the items archive, which has a generation of its own.
    ItemsJson,
    /// `/{generation}/items/Q{n}.json`: what Wikidata says of an item a place links to.
    Item { generation: String, item: u64 },
    /// `/{generation}/items/Q{n}/{role}/{width}`: one of the item's pictures, at a width
    /// Wikimedia renders. An item and not a file, so that only the files the archive names
    /// are fetched through here: this is not an open mirror of Commons.
    Picture {
        generation: String,
        item: u64,
        role: Role,
        width: u32,
    },
    /// `/where`: roughly where the reader asking is, from the edge's own view of the
    /// connection.
    ///
    /// Its own route, and generation-less, because it is the one answer here that depends
    /// on who is asking rather than on what is in the bucket. Keeping it apart is what lets
    /// every other URL stay a pure function of its path and its query, cacheable by the
    /// edge and by the browser, the way the tile side already is.
    Where,
    /// `/routes.json`: the way in to the routing archives, one per profile, each an object
    /// with a generation of its own.
    RoutesJson,
    /// `/{generation}/{profile}?from=…&via=…&to=…`: the fastest route between two points
    /// through any `via` for a profile, from the archive of that profile whose generation
    /// this is.
    Route {
        generation: String,
        profile: Profile,
    },
    /// `POST /{generation}/{profile}/tours`: the tours a fleet should drive to do the jobs
    /// the body asks for, planned over the roads of that profile's archive. Not cached: a
    /// problem is a body, not a URL.
    Tours {
        generation: String,
        profile: Profile,
    },
    /// `/{generation}/{profile}/circuit?geometry=…&variant=…&classes=…&start=…`: the circuit
    /// that covers every road of a region and comes back, over the roads of that profile's
    /// archive.
    Circuit {
        generation: String,
        profile: Profile,
    },
}

impl Route {
    /// The generation the path was asked under, or `None` for the way in.
    #[must_use]
    pub fn generation(&self) -> Option<&str> {
        match self {
            Route::Latest
            | Route::SearchJson
            | Route::ItemsJson
            | Route::Where
            | Route::RoutesJson => None,
            Route::TileJson { generation }
            | Route::Tile { generation, .. }
            | Route::Search { generation }
            | Route::Here { generation }
            | Route::Around { generation }
            | Route::Within { generation }
            | Route::Item { generation, .. }
            | Route::Picture { generation, .. }
            | Route::Route { generation, .. }
            | Route::Tours { generation, .. }
            | Route::Circuit { generation, .. } => Some(generation),
        }
    }

    /// The service that answers this route. The other answers it with a 404, so that each
    /// host offers its own routes and no others.
    #[must_use]
    pub fn service(&self) -> Service {
        match self {
            Route::Latest | Route::TileJson { .. } | Route::Tile { .. } => Service::Tiles,
            Route::SearchJson
            | Route::Search { .. }
            | Route::Here { .. }
            | Route::Around { .. }
            | Route::Within { .. }
            | Route::ItemsJson
            | Route::Item { .. }
            | Route::Picture { .. }
            | Route::Where => Service::Places,
            Route::RoutesJson
            | Route::Route { .. }
            | Route::Tours { .. }
            | Route::Circuit { .. } => Service::Routes,
        }
    }
}

/// Which of the three services a deployment is: the crate is deployed once on each host, and
/// a deployment's `SERVICE` variable says which it is.
///
/// The three share this crate and the bucket and nothing else. Each opens only its own
/// archives, so each scales, caches and fails on its own. What ties the tiles and the places
/// is that a place names the `feature` the tiles draw it as, which holds because both
/// archives are made by the same pipeline run. The routes are made from the same extract,
/// and are tied to the others by nothing but degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    /// The map as it is drawn, at `tiles.`: the tile archive, and the styles, sprites and
    /// glyphs beside it.
    Tiles,
    /// What is on the map, at `places.`: the gazetteer, the items its places link to, and
    /// where the reader is.
    Places,
    /// How to get across it, at `routes.`: the routing archives, one per profile.
    Routes,
}

impl Service {
    /// The service `name` is, as a deployment's `SERVICE` spells it, or `None` for none.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "tiles" => Some(Service::Tiles),
            "places" => Some(Service::Places),
            "routes" => Some(Service::Routes),
            _ => None,
        }
    }
}

/// The profile routes are served for: a car's. The routing crate builds and reads an
/// archive for a bike and for someone on foot too, but each is an object the size of the
/// car's to keep in the bucket, so for now neither is kept nor served: a deployment names
/// one routing archive, this profile's, and a path naming another profile names nothing
/// here. The profile stays in the path, so that serving a second is a second archive and
/// no URL of the first changes.
pub const PROFILE: Profile = Profile::Car;

/// The profile a path's part names, when it is the one served.
fn served(name: &str) -> Option<Profile> {
    name.parse().ok().filter(|profile| *profile == PROFILE)
}

/// The route a path names, or `None` when it names nothing served here.
#[must_use]
pub fn route(path: &str) -> Option<Route> {
    if path == "/tiles.json" {
        return Some(Route::Latest);
    }
    if path == "/search.json" {
        return Some(Route::SearchJson);
    }
    if path == "/where" {
        return Some(Route::Where);
    }
    if path == "/items.json" {
        return Some(Route::ItemsJson);
    }
    if path == "/routes.json" {
        return Some(Route::RoutesJson);
    }
    let mut parts = path.strip_prefix('/')?.split('/');
    let generation = parts.next().filter(|part| is_generation(part))?.to_owned();
    let rest: Vec<&str> = parts.collect();
    match rest.as_slice() {
        ["tiles.json"] => Some(Route::TileJson { generation }),
        ["search"] => Some(Route::Search { generation }),
        ["here"] => Some(Route::Here { generation }),
        ["around"] => Some(Route::Around { generation }),
        ["within"] => Some(Route::Within { generation }),
        ["items", item] => {
            let item = numbered(item.strip_suffix(".json")?)?;
            Some(Route::Item { generation, item })
        }
        ["items", item, role, width] => {
            let width = width.parse().ok().filter(|width| WIDTHS.contains(width))?;
            Some(Route::Picture {
                generation,
                item: numbered(item)?,
                role: Role::named(role)?,
                width,
            })
        }
        [z, x, y] => Some(Route::Tile {
            generation,
            coord: tile(z, x, y)?,
        }),
        [profile] => Some(Route::Route {
            generation,
            profile: served(profile)?,
        }),
        [profile, "tours"] => Some(Route::Tours {
            generation,
            profile: served(profile)?,
        }),
        [profile, "circuit"] => Some(Route::Circuit {
            generation,
            profile: served(profile)?,
        }),
        _ => None,
    }
}

/// The generation an archive is served under: its object tag on the bucket, kept to what
/// a URL can carry unquoted. An object tag is a hexadecimal checksum, or one followed by a
/// dash and a part count when it was uploaded in parts.
#[must_use]
pub fn generation(etag: &str) -> String {
    etag.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect()
}

/// The widths a picture is served at: some of the steps Wikimedia renders thumbnails at.
/// Any other width it refuses, so a URL asking for one names nothing here rather than a
/// request that would fail upstream.
const WIDTHS: [u32; 5] = [120, 250, 330, 500, 960];

/// An item's number from its name in a path, `Q72`.
fn numbered(name: &str) -> Option<u64> {
    name.strip_prefix('Q')?
        .parse()
        .ok()
        .filter(|&number| number > 0)
}

/// The tile a path's last three parts name: `14/8529/5781`, with `.mvt` or `.pbf` or bare.
#[must_use]
pub fn tile(z: &str, x: &str, y: &str) -> Option<TileCoord> {
    let y = y
        .strip_suffix(".mvt")
        .or_else(|| y.strip_suffix(".pbf"))
        .unwrap_or(y);
    TileCoord::new(z.parse().ok()?, x.parse().ok()?, y.parse().ok()?)
}

fn is_generation(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// The archive's metadata, which an export writes as its tile description, with the tile
/// URL pointed at this Worker under the generation and the deepest zoom raised to the one
/// the Worker cuts down to. The tile URL carries `key`, the key the description was asked
/// with, since a map asks for the tiles it names without adding one of its own.
///
/// # Errors
///
/// When the metadata is not a JSON object.
pub fn tilejson(
    metadata: &str,
    origin: &str,
    generation: &str,
    maxzoom: u8,
    key: Option<&ApiKey>,
) -> Result<String, serde_json::Error> {
    let mut description: Map<String, Value> = serde_json::from_str(metadata)?;
    let tiles = format!("{origin}/{generation}/{{z}}/{{x}}/{{y}}.mvt");
    description.insert("tiles".into(), json!([api_key::with_key(&tiles, key)]));
    description.insert("maxzoom".into(), json!(maxzoom));
    serde_json::to_string(&description)
}

/// Whether a path names a style: `/style.json`, or a theme's `/style.{theme}.json`, as the
/// tiles' build names them (`apps/tiles/scripts/style.mjs`).
#[must_use]
pub fn is_style(path: &str) -> bool {
    path.strip_prefix("/style")
        .and_then(|rest| rest.strip_suffix(".json"))
        .is_some_and(|theme| {
            theme.is_empty()
                || theme
                    .strip_prefix('.')
                    .is_some_and(|name| !name.is_empty() && !name.contains(['/', '.']))
        })
}

/// A style as this Worker serves it: every path it names -- its sources' descriptions, its
/// sprites, its glyphs -- an absolute URL on `origin` carrying `key`.
///
/// The style is built naming them by path, which is what lets one build be served from
/// `wrangler dev`, from `*.workers.dev` and from `tiles.arpentry.com`. `MapLibre` rejects a
/// sprite that is not an absolute URL, and asks for a source's description and its tiles with
/// no key unless the URL carries one, so a style handed to a customer's map as it is built
/// draws nothing. What is already a URL is left as it is: a source of someone else's.
///
/// # Errors
///
/// When the style is not a JSON object.
pub fn restyled(
    style: &str,
    origin: &str,
    key: Option<&ApiKey>,
) -> Result<String, serde_json::Error> {
    let mut style: Map<String, Value> = serde_json::from_str(style)?;
    let resolve = |value: &mut Value| {
        if let Some(path) = value.as_str().filter(|path| path.starts_with('/')) {
            *value = json!(api_key::with_key(&format!("{origin}{path}"), key));
        }
    };
    if let Some(sources) = style.get_mut("sources").and_then(Value::as_object_mut) {
        for source in sources.values_mut() {
            if let Some(url) = source.get_mut("url") {
                resolve(url);
            }
        }
    }
    match style.get_mut("sprite") {
        // A style may name several sprites, each `{id, url}`.
        Some(Value::Array(sprites)) => {
            for sprite in sprites {
                if let Some(url) = sprite.get_mut("url") {
                    resolve(url);
                }
            }
        }
        Some(sprite) => resolve(sprite),
        None => {}
    }
    if let Some(glyphs) = style.get_mut("glyphs") {
        resolve(glyphs);
    }
    serde_json::to_string(&style)
}

/// What a reader is told about the gazetteer: where to ask, under the generation that is
/// current, as a URL template naming the parameters a query carries.
///
/// A discovery document rather than a fixed URL, for the same reason the tiles have one: the
/// gazetteer's generation is its object's tag, so it changes whenever the archive does, and
/// a search box that named a generation would go stale the next time one was uploaded.
///
/// `at` is where the reader is, as `lon,lat`, and is not the same parameter as `lon`/`lat`,
/// which are where the map is looking. A reader in Lausanne looking at Tokyo has both.
#[must_use]
pub fn searchjson(origin: &str, generation: &str, entries: u64) -> String {
    json!({
        "search": format!("{origin}/{generation}/search{{?q,lon,lat,z,at,limit}}"),
        "here": format!("{origin}/{generation}/here{{?lon,lat,z,name}}"),
        "around": format!("{origin}/{generation}/around{{?lon,lat,radius,kinds,limit,lang,articles}}"),
        "within": format!("{origin}/{generation}/within{{?bbox,kinds,limit,lang,articles}}"),
        "generation": generation,
        "entries": entries,
    })
    .to_string()
}

/// What a reader is told about the items archive: where to ask for an item and for its
/// pictures, under the generation that is current, and at which widths.
#[must_use]
pub fn itemsjson(origin: &str, generation: &str, count: u64) -> String {
    json!({
        "item": format!("{origin}/{generation}/items/{{item}}.json"),
        "picture": format!("{origin}/{generation}/items/{{item}}/{{role}}/{{width}}"),
        "widths": WIDTHS,
        "generation": generation,
        "items": count,
    })
    .to_string()
}

/// What a reader is told about the routing archives: for each profile, where to ask it for
/// a route, where to post it a problem of tours and where to ask it for a circuit, under its
/// archive's current generation, and the classes of road a circuit may be asked to cover.
///
/// Each profile is an archive of its own, uploaded on its own, so each has a generation of
/// its own; a page reads them here rather than assuming they move together.
#[must_use]
pub fn routesjson(origin: &str, archives: &[(Profile, &str)]) -> String {
    let profiles: Map<String, Value> = archives
        .iter()
        .map(|&(profile, generation)| {
            (
                profile.name().to_owned(),
                json!({
                    "route": format!("{origin}/{generation}/{profile}{{?from,via*,to}}"),
                    "tours": format!("{origin}/{generation}/{profile}/tours"),
                    "circuit": format!(
                        "{origin}/{generation}/{profile}/circuit{{?geometry,variant,classes,start}}"
                    ),
                    "classes": profile.classes().iter().map(|class| class.name()).collect::<Vec<_>>(),
                    "generation": generation,
                }),
            )
        })
        .collect();
    Value::Object(profiles).to_string()
}

/// The most stops a route may make between its ends. Each is a leg more, found one after
/// the other, so a route's time to answer grows with them. The page offers no more.
pub const MOST_VIA: usize = 8;

/// Where a route is asked from, through and to, in degrees.
#[derive(Debug, Clone, PartialEq)]
pub struct Journey {
    pub from: [f64; 2],
    /// The stops between, in the order the route makes them.
    pub via: Vec<[f64; 2]>,
    pub to: [f64; 2],
}

/// What a route is asked: `from` and `to`, each `lon,lat` in degrees, and any number of
/// `via` up to [`MOST_VIA`], in the order the query names them; or `None` when an end is
/// missing, when any of them is not a place, or when there are too many stops.
///
/// Unlike a search's parameters these have no default: a route from nowhere in particular
/// has no answer to give, and one that skips a stop it was asked to make is not the route
/// asked for.
#[must_use]
pub fn journeyed<'a>(pairs: impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)>) -> Option<Journey> {
    let (mut from, mut via, mut to) = (None, Vec::new(), None);
    for (key, value) in pairs {
        match key.as_ref() {
            "from" => from = point(&value),
            "via" => via.push(point(&value)?),
            "to" => to = point(&value),
            _ => {}
        }
    }
    (via.len() <= MOST_VIA).then_some(Journey {
        from: from?,
        via,
        to: to?,
    })
}

/// What a query asked, read off the URL.
///
/// Every part but the text has a default, so the shortest useful request is `?q=`. A
/// viewport nobody gave is the middle of the world at zoom 0, which is the widest net
/// there is and answers with whatever is prominent enough to mean from anywhere.
///
/// `at` is where the reader is, and is a separate parameter from `lon`/`lat` because it is
/// a separate fact: a reader in Lausanne looking at Tokyo has both, and which of the two
/// answers the query is [`Viewport::anchor`]'s to decide. It is read off the URL rather
/// than off the connection so that the answer stays a function of the URL alone, and the
/// edge may cache it; `/where` is where the connection's own guess comes from.
///
/// Takes the parameters already split and decoded rather than a URL, so that this parses
/// what a query means and leaves what a URL is to whatever handed them over.
#[must_use]
pub fn asked<'a>(pairs: impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)>) -> Query {
    let mut text = String::new();
    let (mut lon, mut lat, mut zoom, mut limit) = (0.0, 0.0, 0u8, None);
    let mut reader = None;
    for (key, value) in pairs {
        match key.as_ref() {
            "q" => text = value.into_owned(),
            "lon" => lon = value.parse().unwrap_or(0.0),
            "lat" => lat = value.parse().unwrap_or(0.0),
            "z" => zoom = value.parse().unwrap_or(0),
            "at" => reader = point(&value),
            "limit" => limit = value.parse().ok(),
            _ => {}
        }
    }
    let centre = mercator::from_degrees(lon, lat);
    let mut viewport = Viewport::new(centre, zoom.min(arpentry_pmtiles::MAX_ZOOM));
    if let Some([lon, lat]) = reader {
        viewport = viewport.with_reader(mercator::from_degrees(lon, lat));
    }
    let query = Query::new(text, viewport);
    match limit {
        // A typeahead shows a handful; nobody reads a hundred, and the cap is what keeps a
        // request from asking the isolate to render the shard.
        Some(limit) => query.with_limit(usize::min(limit, MOST_ANSWERS)),
        None => query,
    }
}

/// What a click on the map asks `/here`.
#[derive(Debug, Clone, PartialEq)]
pub struct Click {
    /// Where the reader clicked, in Web Mercator metres -- or, for a click on something the
    /// map draws, where that thing is drawn.
    pub point: [f64; 2],
    /// How far from `point` the thing meant may lie, in Web Mercator metres: [`REACH`]
    /// pixels at the zoom clicked when the reader clicked the map, and [`DRAWN`] when they
    /// clicked a feature.
    pub reach: f64,
    /// The name of the feature clicked, as the map writes it, when the click was on one
    /// the map draws. A name and not an identifier, because a name is what a tile carries.
    pub name: Option<String>,
}

/// What `/here` is asked: `lon`, `lat` and `z`, and `name` when the reader clicked
/// something the map draws.
///
/// `z` is the zoom the click was made at, fractional as the map has it, because the reach
/// of a click on the map is a distance on the screen, and a pixel is a different distance
/// at every zoom. A request that says nothing is a click at the middle of the world at
/// zoom 0, whose reach is a country and whose answer is whatever lies nearest there.
#[must_use]
pub fn clicked<'a>(pairs: impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)>) -> Click {
    let (mut lon, mut lat, mut zoom) = (0.0, 0.0, 0.0_f64);
    let mut name = None;
    for (key, value) in pairs {
        match key.as_ref() {
            "lon" => lon = value.parse().unwrap_or(0.0),
            "lat" => lat = value.parse().unwrap_or(0.0),
            "z" => zoom = value.parse().unwrap_or(0.0),
            "name" => name = Some(value.into_owned()).filter(|name| !name.trim().is_empty()),
            _ => {}
        }
    }
    let zoom = zoom.clamp(0.0, f64::from(arpentry_pmtiles::MAX_ZOOM));
    // MapLibre draws the world 512 pixels wide at zoom 0, doubling with each zoom.
    let pixel = mercator::WORLD / (512.0 * zoom.exp2());
    Click {
        point: mercator::from_degrees(lon, lat),
        reach: if name.is_some() { DRAWN } else { REACH * pixel },
        name,
    }
}

/// What a reader wants told of a place or an area, whichever they asked about: which
/// entries, and which of their articles.
#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub kinds: Vec<Kind>,
    /// How many entries at most.
    pub limit: usize,
    /// The Wikipedia editions the reader reads, the preferred first. Empty when they did
    /// not say, and each place is then described in the edition it is tagged with.
    pub languages: Vec<String>,
    /// How many articles at most are fetched, the first places' first.
    pub articles: usize,
}

impl Default for Selection {
    /// Every kind but streets, which a town holds by the hundred and which would crowd out
    /// what a reader asks about a place for; a hundred entries; twenty articles.
    fn default() -> Self {
        Self {
            kinds: [
                Kind::Place,
                Kind::Natural,
                Kind::Poi,
                Kind::Administrative,
                Kind::Other,
            ]
            .into(),
            limit: 100,
            languages: Vec::new(),
            articles: 20,
        }
    }
}

impl Selection {
    /// Takes `key` if it is one of a selection's, and says whether it was.
    ///
    /// `kinds` names the kinds of entry wanted, by the names answers give them,
    /// comma-separated; a kind this version does not know names nothing, so `kinds` naming
    /// only such kinds is an empty answer. `lang` lists Wikipedia editions, preferred
    /// first; one that is not an edition is skipped, and so is any past the first
    /// [`MOST_LANGUAGES`]. `limit` and `articles` are counts. What is named twice counts once:
    /// each kind and each edition is looked at for every entry.
    pub fn read(&mut self, key: &str, value: &str) -> bool {
        match key {
            "kinds" => {
                let named = value
                    .split(',')
                    .map(str::trim)
                    .filter_map(|name| Some(Kind::named(name)).filter(|kind| kind.name() == name));
                self.kinds = distinct(named, usize::MAX);
            }
            "limit" => self.limit = value.parse().unwrap_or(self.limit),
            "lang" => {
                let editions = value
                    .split(',')
                    .map(str::trim)
                    .filter(|language| wikipedia::is_edition(language))
                    .map(str::to_owned);
                self.languages = distinct(editions, MOST_LANGUAGES);
            }
            "articles" => self.articles = value.parse().unwrap_or(self.articles),
            _ => return false,
        }
        true
    }

    /// The selection with its counts capped at [`MOST_ENTRIES`] and [`MOST_ARTICLES`].
    fn capped(mut self) -> Self {
        self.limit = self.limit.min(MOST_ENTRIES);
        self.articles = self.articles.min(MOST_ARTICLES);
        self
    }
}

/// The first `most` of `named`, each once, in the order they are named.
fn distinct<T: PartialEq>(named: impl Iterator<Item = T>, most: usize) -> Vec<T> {
    let mut distinct = Vec::new();
    for one in named {
        if distinct.len() == most {
            break;
        }
        if !distinct.contains(&one) {
            distinct.push(one);
        }
    }
    distinct
}

/// What `/around` is asked: a point, how far from it, and what to tell of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Surroundings {
    /// The point asked about, in degrees, as the answer repeats it.
    pub lon: f64,
    pub lat: f64,
    /// How far from it, in metres on the ground.
    pub radius: f64,
    /// Which entries, the nearest first, and which of their articles.
    pub selection: Selection,
}

impl Surroundings {
    /// The point in Web Mercator metres, which is what the gazetteer is asked in.
    #[must_use]
    pub fn point(&self) -> [f64; 2] {
        mercator::from_degrees(self.lon, self.lat)
    }

    /// The radius in Web Mercator metres: a metre on the ground is longer on the plane
    /// the further from the equator it is, by the secant of the latitude, so 500 m around
    /// Lausanne is 727 m of the plane.
    #[must_use]
    pub fn reach(&self) -> f64 {
        self.radius * self.stretch()
    }

    /// How far a distance on the plane is on the ground, in metres: the inverse of
    /// [`reach`](Self::reach). Exact for the short distances a neighbourhood spans, over
    /// which the latitude, and so the stretch, barely changes.
    #[must_use]
    pub fn on_the_ground(&self, plane: f64) -> f64 {
        plane / self.stretch()
    }

    fn stretch(&self) -> f64 {
        1.0 / self.lat.clamp(-85.0, 85.0).to_radians().cos()
    }
}

/// What `/around` is asked: `lon` and `lat`, `radius`, and a [`Selection`].
///
/// Every part has a default, as a search's does. `radius` is in metres on the ground, 500
/// unless asked and at most [`FURTHEST`]. [`Selection::read`] has the rest.
#[must_use]
pub fn surrounded<'a>(pairs: impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)>) -> Surroundings {
    let mut asked = Surroundings {
        lon: 0.0,
        lat: 0.0,
        radius: 500.0,
        selection: Selection::default(),
    };
    for (key, value) in pairs {
        match key.as_ref() {
            "lon" => asked.lon = value.parse().unwrap_or(0.0),
            "lat" => asked.lat = value.parse().unwrap_or(0.0),
            "radius" => asked.radius = value.parse().unwrap_or(asked.radius),
            key => {
                asked.selection.read(key, &value);
            }
        }
    }
    asked.lon = asked.lon.clamp(-180.0, 180.0);
    asked.lat = asked.lat.clamp(-90.0, 90.0);
    asked.radius = if asked.radius.is_finite() {
        asked.radius.clamp(0.0, FURTHEST)
    } else {
        0.0
    };
    asked.selection = asked.selection.capped();
    asked
}

/// What the reader's token says that a request's `Authorization` header carries, as
/// `Bearer {token}`, when `key` verifies it at `now` (seconds since the epoch) and it grants
/// `feature`; `None` for any other header, and for none.
///
/// A bearer token rather than a cookie, because what asks is a script as often as a page, and
/// a token signed in once serves them all until it expires.
#[must_use]
pub fn admitted(
    authorization: Option<&str>,
    key: &VerifyingKey,
    now: u64,
    feature: Feature,
) -> Option<Claims> {
    authorization
        .and_then(|header| header.strip_prefix("Bearer "))
        .and_then(|token| token::verified(token.trim(), key, now))
        .filter(|claims| claims.grants(feature))
}

/// What `/within` is asked: an area, and what to tell of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    /// West, south, east and north, in degrees, as the answer repeats them. `None` for an
    /// area not given, or given as something that is not one, which holds nothing.
    pub bbox: Option<[f64; 4]>,
    /// Which entries, the most prominent first, and which of their articles.
    pub selection: Selection,
}

impl Area {
    /// The area in Web Mercator metres, which is what the gazetteer is asked in.
    #[must_use]
    pub fn rect(&self) -> Option<Rect> {
        self.bbox.map(rect)
    }
}

/// A `west, south, east, north` box in degrees, in Web Mercator metres.
fn rect([west, south, east, north]: [f64; 4]) -> Rect {
    Rect::new(
        mercator::from_degrees(west, south),
        mercator::from_degrees(east, north),
    )
}

/// What `/within` is asked: `bbox`, as `west,south,east,north` in degrees, and a
/// [`Selection`].
///
/// A box of any size, since what bounds the cost of an area is not its size but how many
/// of the gazetteer's shards it is answered from (`Index::within`). A box that is not one
/// -- four numbers out of order, or off the world -- is an area holding nothing, not a
/// failed request, as a malformed `at` is a reader who did not say where they are. So is
/// one crossing the antimeridian, which `west` greater than `east` would mean, and which a
/// map of Switzerland is never asked; reading it as the two boxes either side is for the
/// day one is.
#[must_use]
pub fn bounded<'a>(pairs: impl Iterator<Item = (Cow<'a, str>, Cow<'a, str>)>) -> Area {
    let mut asked = Area {
        bbox: None,
        selection: Selection::default(),
    };
    for (key, value) in pairs {
        match key.as_ref() {
            "bbox" => asked.bbox = bbox(&value),
            key => {
                asked.selection.read(key, &value);
            }
        }
    }
    asked.selection = asked.selection.capped();
    asked
}

/// A `west,south,east,north` box in degrees, or `None` for anything that is not one.
fn bbox(value: &str) -> Option<[f64; 4]> {
    let numbers: Vec<f64> = value
        .split(',')
        .map(|part| part.trim().parse().ok())
        .collect::<Option<_>>()?;
    boxed(numbers.try_into().ok()?)
}

/// Four numbers as a box in degrees, or `None` when they are not one: out of order, or
/// off the world.
#[must_use]
pub fn boxed([west, south, east, north]: [f64; 4]) -> Option<[f64; 4]> {
    let on_the_world =
        |lon: f64, lat: f64| (-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat);
    (on_the_world(west, south) && on_the_world(east, north) && west < east && south < north)
        .then_some([west, south, east, north])
}

/// The widest neighbourhood `/around` answers, in metres on the ground. A town's centre,
/// or a valley's floor; past it the nearest entries are all that fit in an answer anyway.
const FURTHEST: f64 = 5_000.0;

/// The most entries one answer lists.
pub const MOST_ENTRIES: usize = 200;

/// The most Wikipedia editions a reader may prefer: more than anyone reads.
const MOST_LANGUAGES: usize = 10;

/// The most articles one answer fetches.
///
/// Each is a request to Wikipedia, and a Worker on the free plan may make fifty requests
/// to the Internet while answering one; forty leaves room for the pictures a page asks
/// alongside. On the paid plan the limit is ten thousand, and this is a bound on how long
/// a reader waits for the last one instead.
const MOST_ARTICLES: usize = 40;

/// How far from a click, in pixels on the screen, the thing it means may lie.
///
/// About a fingertip: the icons the map draws are some twenty pixels across, so a reader
/// aiming at one lands within this of its point, and a click with nothing that close was
/// not aimed at anything.
const REACH: f64 = 40.0;

/// How far an entry's point may lie from where the map draws its feature,
/// in Web Mercator metres.
///
/// Not a tolerance on the screen but on the data, so the same at every zoom. The two points
/// are computed apart -- the gazetteer's label point and the tiles' -- and a shop mapped
/// twice is merged into one entry up to 50 m from the other on the ground, which Web
/// Mercator stretches by half as much again in Switzerland and twice at the latitude of
/// Oslo. Measured over Lausanne and Zürich on 2026-09-29, no entry lay further than 74 m
/// from where its feature is drawn.
const DRAWN: f64 = 150.0;

/// The most answers one request may ask for.
const MOST_ANSWERS: usize = 50;

/// A `lon,lat` pair in degrees, or `None` for anything that is not one.
///
/// A malformed `at` is a reader who did not say where they are, not a failed request: the
/// search still has a viewport to answer from, so there is no error here to hand back.
fn point(value: &str) -> Option<[f64; 2]> {
    let (lon, lat) = value.split_once(',')?;
    let (lon, lat) = (lon.trim().parse().ok()?, lat.trim().parse().ok()?);
    // Off the map is not a place. Latitude runs past Mercator's own limit here because
    // clamping it is `from_degrees`'s business, not this function's.
    ((-180.0..=180.0).contains(&lon) && (-90.0..=90.0).contains(&lat)).then_some([lon, lat])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divides_the_routes_between_the_services() {
        let tiles = ["/tiles.json", "/a1b2/tiles.json", "/a1b2/14/8529/5781.mvt"];
        let places = [
            "/search.json",
            "/a1b2/search",
            "/a1b2/here",
            "/a1b2/around",
            "/a1b2/within",
            "/items.json",
            "/a1b2/items/Q72.json",
            "/where",
        ];
        for path in tiles {
            assert_eq!(route(path).unwrap().service(), Service::Tiles, "{path}");
        }
        for path in places {
            assert_eq!(route(path).unwrap().service(), Service::Places, "{path}");
        }
        for path in ["/routes.json", "/a1b2/car", "/a1b2/car/tours"] {
            assert_eq!(route(path).unwrap().service(), Service::Routes, "{path}");
        }
        assert_eq!(Service::named("tiles"), Some(Service::Tiles));
        assert_eq!(Service::named("places"), Some(Service::Places));
        assert_eq!(Service::named("routes"), Some(Service::Routes));
        assert_eq!(Service::named("geo"), None);
    }

    #[test]
    fn names_the_tile_and_the_description() {
        let coord = TileCoord::new(14, 8529, 5781).unwrap();
        for path in [
            "/a1b2/14/8529/5781.mvt",
            "/a1b2/14/8529/5781.pbf",
            "/a1b2/14/8529/5781",
        ] {
            assert_eq!(
                route(path),
                Some(Route::Tile {
                    generation: "a1b2".into(),
                    coord
                }),
                "{path}"
            );
        }
        assert_eq!(
            route("/a1b2/tiles.json"),
            Some(Route::TileJson {
                generation: "a1b2".into()
            })
        );
        assert_eq!(
            route("/a1b2/tiles.json").unwrap().generation(),
            Some("a1b2")
        );
        assert_eq!(route("/tiles.json"), Some(Route::Latest));
        assert_eq!(Route::Latest.generation(), None);
    }

    #[test]
    fn names_a_route_by_its_profile() {
        assert_eq!(route("/routes.json"), Some(Route::RoutesJson));
        assert_eq!(
            route("/a1b2/car"),
            Some(Route::Route {
                generation: "a1b2".into(),
                profile: Profile::Car
            })
        );
        assert_eq!(route("/a1b2/car").unwrap().generation(), Some("a1b2"));
        assert_eq!(route("/a1b2/train"), None);
        assert_eq!(
            route("/a1b2/car/tours"),
            Some(Route::Tours {
                generation: "a1b2".into(),
                profile: Profile::Car
            })
        );
        assert_eq!(route("/a1b2/car/tours").unwrap().service(), Service::Routes);
        // A profile the routing crate knows and this Worker does not serve names nothing.
        for path in [
            "/a1b2/bike",
            "/a1b2/foot",
            "/a1b2/bike/tours",
            "/a1b2/foot/circuit",
        ] {
            assert_eq!(route(path), None, "{path}");
        }
        assert_eq!(
            route("/a1b2/car/circuit"),
            Some(Route::Circuit {
                generation: "a1b2".into(),
                profile: Profile::Car
            })
        );
        assert_eq!(
            route("/a1b2/car/circuit").unwrap().service(),
            Service::Routes
        );
    }

    fn journey(pairs: &[(&str, &str)]) -> Option<Journey> {
        journeyed(pairs.iter().map(|(k, v)| (Cow::from(*k), Cow::from(*v))))
    }

    #[test]
    fn a_route_is_asked_between_two_places() {
        assert_eq!(
            journey(&[("from", "6.63,46.52"), ("to", "8.54,47.37")]),
            Some(Journey {
                from: [6.63, 46.52],
                via: vec![],
                to: [8.54, 47.37]
            })
        );
        assert_eq!(journey(&[("from", "6.63,46.52")]), None);
        assert_eq!(journey(&[("from", "6.63,46.52"), ("to", "200,47")]), None);
    }

    #[test]
    fn a_route_makes_its_stops_in_the_order_asked() {
        assert_eq!(
            journey(&[
                ("via", "7.44,46.95"),
                ("from", "6.63,46.52"),
                ("via", "7.59,47.56"),
                ("to", "8.54,47.37"),
            ]),
            Some(Journey {
                from: [6.63, 46.52],
                via: vec![[7.44, 46.95], [7.59, 47.56]],
                to: [8.54, 47.37]
            })
        );
        // A stop that is not a place is not skipped: the route would not be the one asked.
        assert_eq!(
            journey(&[
                ("from", "6.63,46.52"),
                ("via", "here"),
                ("to", "8.54,47.37")
            ]),
            None
        );
        let ends = [("from", "6.63,46.52"), ("to", "8.54,47.37")];
        let stops = |count: usize| {
            let mut pairs = vec![("via", "7.44,46.95"); count];
            pairs.extend(ends);
            journey(&pairs)
        };
        assert!(stops(MOST_VIA).is_some());
        assert_eq!(stops(MOST_VIA + 1), None);
    }

    #[test]
    fn points_each_profile_at_its_generation() {
        let description: Value = serde_json::from_str(&routesjson(
            "https://routes.arpentry.com",
            &[(Profile::Car, "a1b2"), (Profile::Foot, "c3d4")],
        ))
        .unwrap();
        assert_eq!(
            description["car"]["route"],
            "https://routes.arpentry.com/a1b2/car{?from,via*,to}"
        );
        assert_eq!(
            description["car"]["tours"],
            "https://routes.arpentry.com/a1b2/car/tours"
        );
        assert_eq!(
            description["car"]["circuit"],
            "https://routes.arpentry.com/a1b2/car/circuit{?geometry,variant,classes,start}"
        );
        assert_eq!(
            description["car"]["classes"],
            json!(["motorway", "main", "secondary", "local", "service"])
        );
        assert_eq!(description["foot"]["generation"], "c3d4");
        assert!(description.get("bike").is_none());
    }

    #[test]
    fn names_the_gazetteer() {
        assert_eq!(route("/search.json"), Some(Route::SearchJson));
        assert_eq!(
            route("/a1b2/here"),
            Some(Route::Here {
                generation: "a1b2".into()
            })
        );
        assert_eq!(Route::SearchJson.generation(), None);
        assert_eq!(
            route("/a1b2/search"),
            Some(Route::Search {
                generation: "a1b2".into()
            })
        );
        assert_eq!(route("/a1b2/search").unwrap().generation(), Some("a1b2"));
        // Where the reader is does not live under a generation: it is about them, not
        // about the archive.
        assert_eq!(route("/where"), Some(Route::Where));
        assert_eq!(Route::Where.generation(), None);
    }

    #[test]
    fn points_the_search_here() {
        let served: Value =
            serde_json::from_str(&searchjson("https://arpentry.com", "a1b2", 555_286)).unwrap();
        assert_eq!(
            served["search"],
            "https://arpentry.com/a1b2/search{?q,lon,lat,z,at,limit}"
        );
        assert_eq!(
            served["here"],
            "https://arpentry.com/a1b2/here{?lon,lat,z,name}"
        );
        assert_eq!(served["entries"], 555_286);
    }

    #[test]
    fn names_what_is_around() {
        assert_eq!(
            route("/a1b2/around"),
            Some(Route::Around {
                generation: "a1b2".into()
            })
        );
        assert_eq!(route("/a1b2/around").unwrap().generation(), Some("a1b2"));
        assert_eq!(route("/a1b2/around/more"), None);
        let served: Value =
            serde_json::from_str(&searchjson("https://arpentry.com", "a1b2", 1)).unwrap();
        assert_eq!(
            served["around"],
            "https://arpentry.com/a1b2/around{?lon,lat,radius,kinds,limit,lang,articles}"
        );
    }

    fn surroundings(pairs: &[(&str, &str)]) -> Surroundings {
        surrounded(pairs.iter().map(|(k, v)| (Cow::from(*k), Cow::from(*v))))
    }

    #[test]
    fn what_is_around_has_a_default_for_everything_but_the_point() {
        let asked = surroundings(&[("lon", "6.63"), ("lat", "46.52")]);
        assert!((asked.radius - 500.0).abs() < f64::EPSILON);
        assert_eq!(asked.selection, Selection::default());
        assert!(!asked.selection.kinds.contains(&Kind::Street));
        assert!(asked.selection.kinds.contains(&Kind::Poi));
        assert_eq!((asked.selection.limit, asked.selection.articles), (100, 20));
        assert!(asked.selection.languages.is_empty());
        assert!(near(asked.point(), mercator::from_degrees(6.63, 46.52)));
    }

    #[test]
    fn what_is_around_is_capped_and_reads_only_what_it_knows() {
        let asked = surroundings(&[
            ("radius", "1e9"),
            ("limit", "100000"),
            ("articles", "1000"),
            ("kinds", "poi, street,shops,poi"),
            ("lang", "fr,EN,evil.com,de,fr"),
        ]);
        assert!((asked.radius - FURTHEST).abs() < f64::EPSILON);
        let chosen = asked.selection;
        assert_eq!(
            (chosen.limit, chosen.articles),
            (MOST_ENTRIES, MOST_ARTICLES)
        );
        assert_eq!(chosen.kinds, [Kind::Poi, Kind::Street]);
        assert_eq!(chosen.languages, ["fr", "de"]);
        let many: Vec<String> = ('a'..='z').map(|letter| format!("a{letter}")).collect();
        let chosen = surroundings(&[("lang", &many.join(","))]).selection;
        assert_eq!(chosen.languages, many[..MOST_LANGUAGES]);
        assert!(
            surroundings(&[("kinds", "shops")])
                .selection
                .kinds
                .is_empty()
        );
        assert!(surroundings(&[("radius", "NaN")]).radius.abs() < f64::EPSILON);
        assert!(surroundings(&[("radius", "-5")]).radius.abs() < f64::EPSILON);
    }

    #[test]
    fn a_feature_is_for_a_reader_granted_it() {
        const FEATURE: Feature = Feature {
            name: "beta",
            refusal: "",
        };
        let (signing, key) = token::tests::keys();
        let token = |payload| token::tests::signed(&signing, "EdDSA", payload);
        let granted = token(r#"{"sub":"g","role":"reader","features":["beta"],"exp":2000}"#);
        let other = token(r#"{"sub":"c","role":"reader","features":["keys"],"exp":2000}"#);
        let free = token(r#"{"sub":"f","role":"reader","features":[],"exp":2000}"#);
        let admin = token(r#"{"sub":"a","role":"admin","features":[],"exp":2000}"#);
        let unsaid = token(r#"{"sub":"a","role":"admin","exp":2000}"#);
        let open = |header: Option<&str>, now| admitted(header, &key, now, FEATURE);
        for header in [format!("Bearer {granted}"), format!("Bearer {granted} ")] {
            assert_eq!(open(Some(&header), 1500).unwrap().sub, "g");
        }
        for (why, refused, now) in [
            ("no header", None, 1500),
            ("not a bearer", Some(granted.clone()), 1500),
            ("basic", Some(format!("Basic {granted}")), 1500),
            ("no token", Some("Bearer ".to_owned()), 1500),
            ("another feature", Some(format!("Bearer {other}")), 1500),
            ("the free plan", Some(format!("Bearer {free}")), 1500),
            ("an admin", Some(format!("Bearer {admin}")), 1500),
            (
                "signed before plans",
                Some(format!("Bearer {unsaid}")),
                1500,
            ),
            ("expired", Some(format!("Bearer {granted}")), 2000),
        ] {
            assert_eq!(open(refused.as_deref(), now), None, "{why}");
        }
    }

    fn area(pairs: &[(&str, &str)]) -> Area {
        bounded(pairs.iter().map(|(k, v)| (Cow::from(*k), Cow::from(*v))))
    }

    #[test]
    fn names_what_is_in_an_area() {
        assert_eq!(
            route("/a1b2/within"),
            Some(Route::Within {
                generation: "a1b2".into()
            })
        );
        assert_eq!(route("/a1b2/within").unwrap().generation(), Some("a1b2"));
        let served: Value =
            serde_json::from_str(&searchjson("https://arpentry.com", "a1b2", 1)).unwrap();
        assert_eq!(
            served["within"],
            "https://arpentry.com/a1b2/within{?bbox,kinds,limit,lang,articles}"
        );
    }

    #[test]
    fn an_area_is_four_numbers_in_order_and_reads_a_selection() {
        let asked = area(&[
            ("bbox", "6.60, 46.50,6.66,46.54"),
            ("kinds", "place"),
            ("limit", "9999"),
        ]);
        assert_eq!(asked.bbox, Some([6.60, 46.50, 6.66, 46.54]));
        assert_eq!(asked.selection.kinds, [Kind::Place]);
        assert_eq!(asked.selection.limit, MOST_ENTRIES);
        let rect = asked.rect().expect("an area");
        assert!(near(rect.min, mercator::from_degrees(6.60, 46.50)));
        assert!(near(rect.max, mercator::from_degrees(6.66, 46.54)));
        // An area not given, or given as something that is not one, holds nothing.
        for malformed in [
            "",
            "6.6,46.5,6.7",
            "6.6,46.5,6.7,46.6,1",
            "6.7,46.5,6.6,46.6",
            "6.6,46.6,6.7,46.5",
            "6.6,46.5,6.6,46.6",
            "-181,46.5,6.7,46.6",
            "6.6,46.5,6.7,91",
            "a,b,c,d",
        ] {
            assert_eq!(area(&[("bbox", malformed)]).bbox, None, "{malformed:?}");
        }
        assert_eq!(area(&[]).rect(), None);
    }

    #[test]
    fn a_metre_on_the_ground_is_longer_on_the_plane_away_from_the_equator() {
        let at = |lat: &str| surroundings(&[("lat", lat), ("radius", "500")]);
        assert!((at("0").reach() - 500.0).abs() < 1e-9);
        // At Lausanne's latitude, by the secant of 46.52 degrees.
        assert!(
            (at("46.52").reach() - 726.7).abs() < 0.1,
            "{}",
            at("46.52").reach()
        );
        // And back again.
        let lausanne = at("46.52");
        assert!((lausanne.on_the_ground(lausanne.reach()) - 500.0).abs() < 1e-9);
    }

    #[test]
    fn names_an_item_and_its_pictures() {
        assert_eq!(route("/items.json"), Some(Route::ItemsJson));
        assert_eq!(Route::ItemsJson.generation(), None);
        assert_eq!(
            route("/a1b2/items/Q72.json"),
            Some(Route::Item {
                generation: "a1b2".into(),
                item: 72
            })
        );
        assert_eq!(
            route("/a1b2/items/Q72/logo/330"),
            Some(Route::Picture {
                generation: "a1b2".into(),
                item: 72,
                role: Role::Logo,
                width: 330
            })
        );
        for path in [
            "/a1b2/items/72.json",
            "/a1b2/items/Q72",
            "/a1b2/items/Q0.json",
            "/a1b2/items/Q72/image/400",
            "/a1b2/items/Q72/portrait/330",
            "/a1b2/items/Q72/image/330/more",
        ] {
            assert_eq!(route(path), None, "{path}");
        }
        let served: Value =
            serde_json::from_str(&itemsjson("https://arpentry.com", "c3", 9)).unwrap();
        assert_eq!(served["item"], "https://arpentry.com/c3/items/{item}.json");
        assert_eq!(served["widths"][2], 330);
    }

    #[test]
    fn names_nothing_else() {
        for path in [
            "/",
            "/tiles.json/",
            "/a1b2",
            "/a1b2/14/8529",
            "/a1b2/1/5/0.mvt",
            "/a1b2/14/x/5781.mvt",
            "/../14/8529/5781.mvt",
            "/a1b2/14/8529/5781.mvt/more",
            "a1b2/14/8529/5781.mvt",
            "/search",
            "/a1b2/search/more",
        ] {
            assert_eq!(route(path), None, "{path}");
        }
    }

    #[test]
    fn keeps_of_an_object_tag_what_a_url_carries() {
        assert_eq!(
            generation("\"d41d8cd98f00b204e9800998ecf8427e\""),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(generation("W/\"abc-12\""), "Wabc-12");
    }

    #[test]
    fn points_the_description_here() {
        let served = tilejson(
            r#"{"name":"basemap","minzoom":0,"maxzoom":14,"tiles":["http://localhost:9000/tiles/{z}/{x}/{y}.mvt"]}"#,
            "https://tiles.example.com",
            "a1b2",
            20,
            None,
        )
        .unwrap();
        let description: Value = serde_json::from_str(&served).unwrap();
        assert_eq!(description["name"], "basemap");
        assert_eq!(description["minzoom"], 0);
        assert_eq!(description["maxzoom"], 20);
        assert_eq!(
            description["tiles"],
            json!(["https://tiles.example.com/a1b2/{z}/{x}/{y}.mvt"])
        );
        assert!(tilejson("[]", "https://x", "g", 20, None).is_err());
    }

    const KEY: &str = "pk_0123456789abcdefghijABCDEFGHIJ01";

    #[test]
    fn carries_the_key_on_to_the_tiles() {
        let key = ApiKey::parse(KEY).unwrap();
        let served = tilejson("{}", "https://t.com", "a1b2", 20, Some(&key)).unwrap();
        let description: Value = serde_json::from_str(&served).unwrap();
        assert_eq!(
            description["tiles"],
            json!([format!(
                "https://t.com/a1b2/{{z}}/{{x}}/{{y}}.mvt?key={KEY}"
            )])
        );
    }

    #[test]
    fn knows_a_style_by_its_path() {
        for path in [
            "/style.json",
            "/style.night.json",
            "/style.openstreetmap.json",
        ] {
            assert!(is_style(path), "{path}");
        }
        for path in [
            "/themes.json",
            "/style..json",
            "/style.a.b.json",
            "/styles.json",
            "/style.json/x",
            "/assets/style.json",
        ] {
            assert!(!is_style(path), "{path}");
        }
    }

    #[test]
    fn resolves_a_style_against_this_worker() {
        let built = r#"{"version":8,"sprite":"/assets/icons/icons",
            "glyphs":"/assets/fonts/{fontstack}/{range}.pbf",
            "sources":{"arpentry":{"type":"vector","url":"/tiles.json"},
                "other":{"type":"vector","url":"https://elsewhere.com/tiles.json"},
                "selection":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},
            "layers":[]}"#;
        let key = ApiKey::parse(KEY).unwrap();
        let style: Value =
            serde_json::from_str(&restyled(built, "https://t.com", Some(&key)).unwrap()).unwrap();
        assert_eq!(
            style["sprite"],
            format!("https://t.com/assets/icons/icons?key={KEY}")
        );
        assert_eq!(
            style["glyphs"],
            format!("https://t.com/assets/fonts/{{fontstack}}/{{range}}.pbf?key={KEY}")
        );
        assert_eq!(
            style["sources"]["arpentry"]["url"],
            format!("https://t.com/tiles.json?key={KEY}")
        );
        assert_eq!(
            style["sources"]["other"]["url"],
            "https://elsewhere.com/tiles.json"
        );
        assert_eq!(style["sources"]["selection"]["data"]["features"], json!([]));

        let style: Value =
            serde_json::from_str(&restyled(built, "https://t.com", None).unwrap()).unwrap();
        assert_eq!(style["sprite"], "https://t.com/assets/icons/icons");

        let sprites = r#"{"sprite":[{"id":"a","url":"/assets/a"}]}"#;
        let style: Value =
            serde_json::from_str(&restyled(sprites, "https://t.com", None).unwrap()).unwrap();
        assert_eq!(style["sprite"][0]["url"], "https://t.com/assets/a");
        assert!(restyled("[]", "https://t.com", None).is_err());
    }

    #[test]
    fn a_click_reaches_a_fingertip_whatever_the_zoom() {
        let click = |z: &str| {
            let pairs = [("lon", "6.63"), ("lat", "46.52"), ("z", z)];
            clicked(pairs.iter().map(|(k, v)| (Cow::from(*k), Cow::from(*v))))
        };
        let Click { point, reach, name } = click("16");
        assert_eq!(name, None);
        let expected = mercator::from_degrees(6.63, 46.52);
        assert!((point[0] - expected[0]).abs() < 1e-6 && (point[1] - expected[1]).abs() < 1e-6);
        // Forty pixels at zoom 16 is about forty-eight Web Mercator metres.
        assert!((reach - 47.8).abs() < 0.1, "{reach}");
        // A zoom further in, a pixel is half as far; half a zoom, a root of two.
        assert!((click("17").reach * 2.0 - reach).abs() < 1e-9);
        assert!((click("16.5").reach * 2_f64.sqrt() - reach).abs() < 1e-9);
    }

    #[test]
    fn a_click_on_a_feature_names_it_and_reaches_as_far_at_every_zoom() {
        let click = |z: &str| {
            let pairs = [
                ("lon", "6.63"),
                ("lat", "46.52"),
                ("z", z),
                ("name", "Café de Grancy"),
            ];
            clicked(pairs.iter().map(|(k, v)| (Cow::from(*k), Cow::from(*v))))
        };
        assert_eq!(click("16").name.as_deref(), Some("Café de Grancy"));
        assert!((click("16").reach - DRAWN).abs() < f64::EPSILON);
        assert!((click("19").reach - DRAWN).abs() < f64::EPSILON);
    }

    fn query(pairs: &[(&str, &str)]) -> Query {
        asked(pairs.iter().map(|(k, v)| (Cow::from(*k), Cow::from(*v))))
    }

    /// Within a metre, which is as near as two points in Web Mercator metres need to be for
    /// a test that cares which point was read and not how it was rounded.
    fn near(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1.0 && (a[1] - b[1]).abs() < 1.0
    }

    #[test]
    fn a_query_reads_the_viewport_and_the_reader_apart() {
        // Looking at Zürich from Lausanne: two points, and the URL has to carry both or the
        // gazetteer cannot tell `pizza near me` from `pizza in Zürich`.
        let asked = query(&[
            ("q", "pizza"),
            ("lon", "8.54"),
            ("lat", "47.37"),
            ("z", "12"),
            ("at", "6.63,46.52"),
        ]);
        assert_eq!(asked.text, "pizza");
        assert_eq!(asked.viewport.zoom, 12);
        assert!(near(
            asked.viewport.centre,
            mercator::from_degrees(8.54, 47.37)
        ));
        assert!(near(
            asked
                .viewport
                .reader
                .expect("the reader said where they are"),
            mercator::from_degrees(6.63, 46.52)
        ));
        // Two hundred kilometres apart at a city's zoom, so the map's own centre answers.
        assert!(near(asked.viewport.anchor(), asked.viewport.centre));
    }

    #[test]
    fn a_reader_who_said_nothing_is_answered_from_the_centre() {
        let asked = query(&[("q", "gen"), ("lon", "6.14"), ("lat", "46.2"), ("z", "10")]);
        assert_eq!(asked.viewport.reader, None);
        assert!(near(asked.viewport.anchor(), asked.viewport.centre));
    }

    #[test]
    fn an_at_that_is_not_a_place_is_no_at_at_all() {
        // A reader who did not say where they are, not a request to refuse: the viewport
        // still answers, so there is no failure here to hand back.
        for malformed in [
            "",
            "6.63",
            "6.63,",
            "here",
            "6.63,46.52,9",
            "999,46.52",
            "6.63,91",
        ] {
            assert_eq!(point(malformed), None, "{malformed:?}");
        }
        assert_eq!(point(" 6.63 , 46.52 "), Some([6.63, 46.52]));
        assert_eq!(point("-180,-90"), Some([-180.0, -90.0]));
    }

    #[test]
    fn a_limit_is_capped_and_a_missing_one_is_the_typeahead_default() {
        assert_eq!(query(&[("q", "a"), ("limit", "3")]).limit, 3);
        assert_eq!(query(&[("q", "a"), ("limit", "5000")]).limit, MOST_ANSWERS);
    }
}
