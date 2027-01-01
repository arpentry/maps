//! The fetch handler: the archive, opened once per isolate and again once it is replaced,
//! answering every route.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::{self, Display};
use std::rc::Rc;
use std::thread::LocalKey;

use arpentry_collection::mercator;
use arpentry_pipeline::AsyncArchive;
use arpentry_pmtiles::{AsyncReadAt, Compression};
use arpentry_search::{Details, Hours, Index, Kind};
use arpentry_wikidata::{Items, Role};
use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use worker::{
    Cache, Context, EncodeBody, Env, Error, Fetch, Headers, Method, Request, RequestInit, Response,
    Result, Url, console_error,
};

use crate::about;
use crate::admission;
use crate::api_key::{self, ApiKey};
use crate::r2::R2;
use crate::route::{self, Route, Service};
use crate::routes;

/// The bucket binding and the variables `wrangler.toml` declares.
pub(crate) const BUCKET: &str = "ARCHIVE";
/// Which service this deployment is: `tiles`, `places` or `routes`; see [`Service`].
const SERVICE: &str = "SERVICE";
const KEY: &str = "ARCHIVE_KEY";
/// The map's static files -- its styles, and the sprites and glyphs they name: every path
/// that is not a route of this Worker's; see [`asset`].
const ASSETS: &str = "ASSETS";
/// The gazetteer's object in the same bucket. Absent means this deployment serves tiles
/// only, which is a working deployment and not a failure.
const SEARCH_KEY: &str = "SEARCH_KEY";
/// The items archive's object in the same bucket: what Wikidata says of the items the
/// places link to. Absent means a card shows what the gazetteer says and nothing more.
pub(crate) const ITEMS_KEY: &str = "ITEMS_KEY";
const MAX_ZOOM: &str = "MAX_ZOOM";
const DEFAULT_MAX_ZOOM: u8 = 20;

/// A year: every URL carries the generation, so nothing served under one ever changes.
const CACHE_CONTROL: &str = "public, max-age=31536000, immutable";

/// A month, for a picture: its file is named by the archive, but Commons can replace the
/// file under the name, so a picture is kept long and not for ever.
const PICTURE_CACHE_CONTROL: &str = "public, max-age=2592000";

/// A minute, for a picture Wikimedia did not give: long enough to spare it a page asking
/// again at once, short enough that a passing failure passes.
const MISSING_PICTURE_CACHE_CONTROL: &str = "public, max-age=60";

/// Where whoever runs this deployment is reached, for Wikimedia: a page's URL or a mail
/// address. Absent means the origin the Worker answers at; see [`user_agent`].
const CONTACT: &str = "CONTACT";

/// The most bytes of a request's body that are read: several times what a problem of
/// tours takes, which has a limit of its own.
const MOST_BODY: usize = 256 << 10;

/// Where a Commons file is asked for at a width. The stable way in: it redirects to wherever
/// Wikimedia keeps its thumbnails this year, and the archive names files and nothing else.
const FILE_PATH: &str = "https://commons.wikimedia.org/wiki/Special:FilePath";

/// The archive an isolate has opened, with what every request needs of it.
struct Opened {
    archive: AsyncArchive<R2>,
    generation: String,
    metadata: String,
}

/// The gazetteer an isolate has opened.
pub struct Gazetteer {
    pub index: Index<R2>,
    generation: String,
}

impl fmt::Debug for Gazetteer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gazetteer")
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

impl Gazetteer {
    /// The gazetteer a URL under `generation` asks for, or, when the bucket holds another, the
    /// 404 that says which.
    ///
    /// # Errors
    ///
    /// When this deployment names no gazetteer, or the bucket's cannot be opened.
    pub async fn under(
        env: &Env,
        generation: &str,
    ) -> Result<std::result::Result<Rc<Self>, Response>> {
        let held = holding::<Self>(env, generation).await?;
        if held.generation == generation {
            return Ok(Ok(held));
        }
        elsewhere(&format!(
            "not this gazetteer: its generation is {}, so it answers under /{}/",
            held.generation, held.generation
        ))
        .map(Err)
    }
}

/// The items archive an isolate has opened.
pub(crate) struct Described {
    pub(crate) items: Items<R2>,
    generation: String,
}

/// What an isolate keeps of one kind, by key in the bucket.
pub type Held<T> = RefCell<BTreeMap<String, Rc<T>>>;

thread_local! {
    /// Opened by the first request an isolate answers and kept for the ones after: one
    /// header read per isolate, not per request, and the decoded ancestors with it.
    static OPENED: Held<Opened> = const { RefCell::new(BTreeMap::new()) };

    /// The gazetteer, opened apart from the tiles and only when something asks it: a
    /// deployment that serves tiles alone should pay nothing for a search it never answers.
    /// Kept for the isolate's life, which is what keeps the opened shards of one reader's
    /// viewport across the keystrokes of one word.
    static SEARCHING: Held<Gazetteer> = const { RefCell::new(BTreeMap::new()) };

    /// The items archive, opened, like the gazetteer, only when something asks it. Kept
    /// for the isolate's life, with the blocks it read last: a reader opening one shop
    /// after another reads the same brand each time.
    static DESCRIBING: Held<Described> = const { RefCell::new(BTreeMap::new()) };
}

/// An object of the bucket as an isolate opens and keeps it: the archive, the gazetteer, a
/// routing archive. An isolate keeps one version of each key it was asked for.
///
/// What an isolate keeps is one version of the object, and an upload replaces the object
/// under an isolate that may live for hours. [`current`] and [`holding`] are how a request
/// gets it, and between them a replaced object is noticed on the next way in -- which is
/// what tells a page the generation, so a reload is all a reader needs -- and on the first
/// request for the new generation, which may be sent here by an isolate that noticed first.
/// A request under the old generation is still answered from the version held, and when
/// that has to read, the read fails rather than read the new bytes at the old offsets (see
/// [`R2`]).
#[expect(
    async_fn_in_trait,
    reason = "a Worker runs on one thread, so nothing asks whether opening is `Send`"
)]
pub trait Kept: Sized + 'static {
    /// Where an isolate keeps what it opened.
    const CELL: &'static LocalKey<Held<Self>>;
    /// The version of it `source` is, opened.
    async fn open(env: &Env, source: R2) -> Result<Self>;
    /// The version it is.
    fn generation(&self) -> &str;
}

/// What a deployment keeps one of, under a key its configuration names.
pub trait Named: Kept {
    /// Its key in the bucket, as this deployment names it.
    fn key(env: &Env) -> Result<String>;
}

impl Named for Opened {
    fn key(env: &Env) -> Result<String> {
        Ok(env.var(KEY)?.to_string())
    }
}

impl Kept for Opened {
    const CELL: &'static LocalKey<Held<Self>> = &OPENED;

    async fn open(env: &Env, source: R2) -> Result<Self> {
        let to = env
            .var(MAX_ZOOM)
            .ok()
            .and_then(|zoom| zoom.to_string().parse().ok())
            .unwrap_or(DEFAULT_MAX_ZOOM);
        let generation = source.generation();
        let archive = AsyncArchive::open(source, to).await.map_err(failure)?;
        let metadata = archive.metadata().await.map_err(failure)?;
        Ok(Self {
            archive,
            generation,
            metadata,
        })
    }

    fn generation(&self) -> &str {
        &self.generation
    }
}

impl Named for Gazetteer {
    fn key(env: &Env) -> Result<String> {
        env.var(SEARCH_KEY)
            .map(|key| key.to_string())
            .map_err(|_| Error::RustError("this deployment serves no gazetteer".to_owned()))
    }
}

impl Kept for Gazetteer {
    const CELL: &'static LocalKey<Held<Self>> = &SEARCHING;

    async fn open(_: &Env, source: R2) -> Result<Self> {
        let generation = source.generation();
        let index = Index::open(source).await.map_err(failure)?;
        Ok(Self { index, generation })
    }

    fn generation(&self) -> &str {
        &self.generation
    }
}

impl Named for Described {
    fn key(env: &Env) -> Result<String> {
        env.var(ITEMS_KEY)
            .map(|key| key.to_string())
            .map_err(|_| Error::RustError("this deployment serves no items".to_owned()))
    }
}

impl Kept for Described {
    const CELL: &'static LocalKey<Held<Self>> = &DESCRIBING;

    async fn open(_: &Env, source: R2) -> Result<Self> {
        let generation = source.generation();
        let items = Items::open(source).await.map_err(failure)?;
        Ok(Self { items, generation })
    }

    fn generation(&self) -> &str {
        &self.generation
    }
}

/// The object as the bucket holds it now: one head, and an opening only when the isolate
/// holds nothing yet or holds a version since replaced. For the way in, which must not name
/// a generation the bucket no longer has.
///
/// # Errors
///
/// When this deployment names no such object, the bucket holds none, or it cannot be opened.
pub async fn current<T: Named>(env: &Env) -> Result<Rc<T>> {
    current_at(env, T::key(env)?).await
}

/// The object as the isolate holds it, when that is the `generation` asked for, without a
/// request; otherwise as it is now, which may be `generation` or may not. For a URL under a
/// generation: the common case costs nothing, and a generation newer than the one held is
/// how a request learns the isolate is behind.
///
/// # Errors
///
/// As [`current`].
pub async fn holding<T: Named>(env: &Env, generation: &str) -> Result<Rc<T>> {
    holding_at(env, T::key(env)?, generation).await
}

/// [`current`], of the object at `key`.
pub(crate) async fn current_at<T: Kept>(env: &Env, key: String) -> Result<Rc<T>> {
    present_at(env, key.clone())
        .await?
        .ok_or_else(|| Error::RustError(format!("there is no {key} in the bucket")))
}

/// [`current_at`], or `None` where the bucket holds nothing at `key`: for what a deployment
/// may hold or not, and says which.
pub(crate) async fn present_at<T: Kept>(env: &Env, key: String) -> Result<Option<Rc<T>>> {
    let Some(source) = R2::find(env.bucket(BUCKET)?, key.clone()).await? else {
        T::CELL.with(|cell| cell.borrow_mut().remove(&key));
        return Ok(None);
    };
    let held = T::CELL.with(|cell| cell.borrow().get(&key).cloned());
    if let Some(held) = held.filter(|held| held.generation() == source.generation()) {
        return Ok(Some(held));
    }
    let opened = Rc::new(T::open(env, source).await?);
    T::CELL.with(|cell| cell.borrow_mut().insert(key, Rc::clone(&opened)));
    Ok(Some(opened))
}

/// [`holding`], of the object at `key`.
pub(crate) async fn holding_at<T: Kept>(env: &Env, key: String, generation: &str) -> Result<Rc<T>> {
    let held = T::CELL.with(|cell| cell.borrow().get(&key).cloned());
    match held.filter(|held| held.generation() == generation) {
        Some(held) => Ok(held),
        None => current_at(env, key).await,
    }
}

/// An answer as a reader's page reads it: degrees, because this is the edge of the system
/// and longitude and latitude live only here.
pub(crate) fn answered(answer: &arpentry_search::Answer) -> Value {
    let [lon, lat] = mercator::to_degrees(answer.point()[0], answer.point()[1]);
    json!({
        "name": answer.name(),
        "names": answer.names(),
        "locality": answer.locality(),
        "kind": answer.kind().name(),
        "prominence": answer.prominence(),
        "lon": lon,
        "lat": lat,
        "feature": answer.feature(),
        "details": detailed(answer.details()),
        "score": answer.score(),
    })
}

/// An answer's details as a page reads them: an object holding only what the entry has,
/// so that a page tests for a key rather than for a null.
///
/// Identifiers are written as their datasets write them, `Q72` rather than 72, since that
/// is what a page puts in a link; hours as their rules, which the page evaluates against
/// its clock -- evaluating them here would make an answer depend on when it was asked, and
/// every answer under a generation is cached for a year.
fn detailed(details: &Details) -> Value {
    let mut out = Map::new();
    let mut put = |key: &str, value: Value| {
        if !value.is_null() {
            out.insert(key.to_owned(), value);
        }
    };

    put(
        "category",
        details.category.as_ref().map_or(Value::Null, |category| {
            json!({
                "key": category.key,
                "values": category.values,
                "specialties": category.specialties,
            })
        }),
    );
    put(
        "address",
        details.address.as_ref().map_or(Value::Null, |address| {
            json!({
                "street": address.street,
                "housenumber": address.housenumber,
                "postcode": address.postcode,
                "city": address.city,
            })
        }),
    );
    put(
        "hours",
        match &details.hours {
            Some(Hours::Schedule(schedule)) => json!({
                "zone": schedule.zone,
                "rules": schedule.rules.iter().map(|rule| json!({
                    "operator": rule.operator.name(),
                    "dates": rule.dates.iter().map(|dates| json!({
                        "start": [dates.start.0, dates.start.1],
                        "end": [dates.end.0, dates.end.1],
                    })).collect::<Vec<_>>(),
                    "weekdays": rule.weekdays.iter().map(|weekdays| json!({
                        "days": weekdays.days,
                        "nth": weekdays.nth,
                    })).collect::<Vec<_>>(),
                    "holidays": rule.holidays,
                    "spans": rule.spans.iter().map(|span| json!({
                        "start": span.start,
                        "end": span.end,
                        "openEnd": span.open_end,
                    })).collect::<Vec<_>>(),
                    "state": rule.state.name(),
                    "comment": rule.comment,
                })).collect::<Vec<_>>(),
            }),
            Some(Hours::Text(text)) => json!({ "text": text }),
            None => Value::Null,
        },
    );
    if !details.phones.is_empty() {
        put("phones", json!(details.phones));
    }
    put("website", json!(details.website));
    put("email", json!(details.email));
    put("brand", json!(details.brand));
    put("operator", json!(details.operator));
    put(
        "wheelchair",
        json!(details.wheelchair.map(arpentry_search::Access::name)),
    );
    put("elevation", json!(details.elevation));
    put("menu", json!(details.menu));
    put(
        "reservation",
        json!(details.reservation.map(arpentry_search::Reservation::name)),
    );
    put("outdoorSeating", json!(details.outdoor_seating));

    let identifiers = identified(&details.identifiers);
    if !identifiers.is_empty() {
        put("identifiers", Value::Object(identifiers));
    }
    Value::Object(out)
}

/// Where else an entry is described, as each dataset writes its identifiers: `Q72` rather
/// than 72, since that is what a page puts in a link. Only what the entry has.
fn identified(ids: &arpentry_search::Identifiers) -> Map<String, Value> {
    let item =
        |number: Option<u64>| number.map_or(Value::Null, |number| json!(format!("Q{number}")));
    // Null for none, so that a page tests for the key as it does for every other.
    let items = |numbers: &[u64]| {
        if numbers.is_empty() {
            Value::Null
        } else {
            numbers.iter().map(|&number| item(Some(number))).collect()
        }
    };
    let mut identifiers = Map::new();
    for (key, value) in [
        ("wikidata", item(ids.wikidata)),
        (
            "wikipedia",
            ids.wikipedia.as_ref().map_or(
                Value::Null,
                |article| json!({ "language": article.language, "title": article.title }),
            ),
        ),
        ("commons", json!(ids.commons)),
        ("brand", items(&ids.brand)),
        ("operator", items(&ids.operator)),
        ("network", items(&ids.network)),
        ("etymology", items(&ids.etymology)),
        (
            "uic",
            ids.uic.map_or(Value::Null, |uic| json!(uic.to_string())),
        ),
    ] {
        if !value.is_null() {
            identifiers.insert(key.to_owned(), value);
        }
    }
    identifiers
}

/// What the gazetteer answers a request with: the answers to what a reader typed, or what
/// they clicked -- the feature itself, or the point of interest nearest a click on the map
/// -- as an answer list of one or none, so that a page reads both the same way.
async fn gazetteered(gazetteer: &Gazetteer, route: &Route, url: &worker::Url) -> Result<String> {
    let body = if matches!(route, Route::Here { .. }) {
        // A click on something the map draws is answered with that thing, and only that
        // thing: a neighbour a few pixels nearer is not what the reader clicked. A click on
        // the map itself is answered with the point of interest nearest it.
        let click = route::clicked(url.query_pairs());
        let here = match &click.name {
            Some(name) => gazetteer.index.named(name, click.point, click.reach).await,
            None => {
                gazetteer
                    .index
                    .nearest(click.point, click.reach, Kind::Poi)
                    .await
            }
        }
        .map_err(failure)?;
        json!({ "answers": here.iter().map(answered).collect::<Vec<_>>() })
    } else {
        let query = route::asked(url.query_pairs());
        let answers = gazetteer.index.search(&query).await.map_err(failure)?;
        json!({
            "query": query.text,
            "answers": answers.iter().map(answered).collect::<Vec<_>>(),
        })
    };
    Ok(body.to_string())
}

/// What the gazetteer answers under its generation: a search, what is here, and what is
/// around or in an area. A search and what is here are kept at the edge as `kept_as`.
async fn searched(
    env: &Env,
    ctx: &Context,
    kept_as: String,
    route: &Route,
    url: &Url,
    origin: &str,
) -> Result<Response> {
    let (Route::Search { generation }
    | Route::Here { generation }
    | Route::Around { generation }
    | Route::Within { generation }) = route
    else {
        unreachable!("only the gazetteer's routes are searched")
    };
    let gazetteer = match Gazetteer::under(env, generation).await? {
        Ok(gazetteer) => gazetteer,
        Err(elsewhere) => return Ok(elsewhere),
    };
    // What is around a point or in an area is streamed, and not kept at the edge whole:
    // it holds what Wikipedia says today, which each article is kept for on its own (see
    // `about`).
    match route {
        Route::Around { .. } => return about::around(env, &gazetteer, url, origin).await,
        Route::Within { .. } => return about::within(env, &gazetteer, url, origin).await,
        _ => {}
    }
    let body = gazetteered(&gazetteer, route, url).await?;
    let response =
        Response::from_bytes(body.into_bytes())?.with_headers(headers("application/json", None)?);
    keep(ctx, kept_as, response)
}

/// What the items archive answers: the way in, an item's record, or one of its pictures.
/// A record is kept at the edge as `kept_as`.
async fn itemized(
    env: &Env,
    ctx: &Context,
    kept_as: String,
    route: &Route,
    origin: &str,
) -> Result<Response> {
    let (Route::Item { generation, item }
    | Route::Picture {
        generation, item, ..
    }) = route
    else {
        // The way in, not cached for the reason the gazetteer's is not.
        let described = current::<Described>(env).await?;
        let description = route::itemsjson(origin, &described.generation, described.items.len());
        let headers = headers("application/json", None)?;
        headers.set("Cache-Control", "no-store")?;
        return Ok(Response::from_bytes(description.into_bytes())?.with_headers(headers));
    };
    let described = holding::<Described>(env, generation).await?;
    if generation != &described.generation {
        return elsewhere(&format!(
            "not these items: their generation is {}, so they answer under /{}/",
            described.generation, described.generation
        ));
    }
    if let Route::Picture { role, width, .. } = *route {
        return pictured(&described, *item, role, width, origin, env, ctx).await;
    }
    let Some(record) = described.items.get(*item).await.map_err(failure)? else {
        return nothing(&format!("these items do not hold Q{item}"));
    };
    let response = Response::from_bytes(record.json().to_string().into_bytes())?
        .with_headers(headers("application/json", None)?);
    keep(ctx, kept_as, response)
}

/// Who is asking, as Wikimedia's policy asks a client to say: what it is and where to
/// reach whoever runs it, which is this deployment's [`CONTACT`] or else its `origin`.
pub(crate) fn user_agent(env: &Env, origin: &str) -> String {
    let contact = env
        .var(CONTACT)
        .map_or_else(|_| origin.to_owned(), |contact| contact.to_string());
    format!("arpentry-maps ({contact}; https://github.com/arpentry/maps)")
}

/// One of an item's pictures at a width, from Commons through the edge.
///
/// Through here rather than linked from the page, so that the page depends on nothing but
/// this Worker and a reader's address is never handed to Wikimedia. Kept by file and width
/// rather than by the URL asked, so that a new generation of the archive, which names the
/// same files, does not fetch them all again.
async fn pictured(
    described: &Described,
    item: u64,
    role: Role,
    width: u32,
    origin: &str,
    env: &Env,
    ctx: &Context,
) -> Result<Response> {
    let record = described.items.get(item).await.map_err(failure)?;
    let Some(image) = record.as_ref().and_then(|record| record.image(role)) else {
        return nothing(&format!("Q{item} has no {}", role.name()));
    };
    let file = image.file.replace(' ', "_");
    let key = kept_as(origin, &["commons", &width.to_string(), &file])?;
    let cache = Cache::default();
    if let Some(hit) = cache.get(key.as_str(), false).await? {
        return Ok(hit);
    }

    let mut upstream = Url::parse(FILE_PATH)?;
    segmented(&mut upstream, &[&file])?;
    upstream
        .query_pairs_mut()
        .append_pair("width", &width.to_string());
    let asking = Headers::new();
    asking.set("User-Agent", &user_agent(env, origin))?;
    let mut init = RequestInit::new();
    init.with_headers(asking);
    let mut fetched = Fetch::Request(Request::new_with_init(upstream.as_str(), &init)?)
        .send()
        .await?;
    if fetched.status_code() != 200 {
        let headers = Headers::new();
        headers.set("Cache-Control", MISSING_PICTURE_CACHE_CONTROL)?;
        headers.set("Access-Control-Allow-Origin", "*")?;
        let status = if fetched.status_code() == 404 {
            404
        } else {
            502
        };
        let reason = format!("Commons answered {} for {file}", fetched.status_code());
        return Ok(Response::error(reason, status)?.with_headers(headers));
    }
    let content_type = fetched
        .headers()
        .get("Content-Type")?
        .unwrap_or_else(|| "application/octet-stream".to_owned());
    let headers = Headers::new();
    headers.set("Content-Type", &content_type)?;
    headers.set("Cache-Control", PICTURE_CACHE_CONTROL)?;
    headers.set("Access-Control-Allow-Origin", "*")?;
    let response = Response::from_bytes(fetched.bytes().await?)?.with_headers(headers);
    keep(ctx, key, response)
}

/// What `req` posts, as `read` reads its body, or what answers a request that posts no such
/// thing: a 405 saying what is `asked` of it, a 413 past [`MOST_BODY`], or a 400 with why
/// `read` could not. The body is counted as it arrives and left there once it is too long,
/// since a request need not say how long it is.
///
/// # Errors
///
/// When the body stops before its end.
pub async fn posted<T, E: Display>(
    req: &mut Request,
    asked: &str,
    read: impl FnOnce(&str) -> std::result::Result<T, E>,
) -> Result<std::result::Result<T, Response>> {
    if req.method() != Method::Post {
        let mut refusal = refused(asked, 405)?;
        refusal.headers_mut().set("Allow", "POST")?;
        return Ok(Err(refusal));
    }
    let mut body = Vec::new();
    // A request with no body at all has no stream; it reads as an empty one.
    if let Ok(mut chunks) = req.stream() {
        while let Some(chunk) = chunks.next().await {
            let chunk = chunk?;
            if body.len() + chunk.len() > MOST_BODY {
                let reason = format!("a request's body is {MOST_BODY} bytes at most");
                return Ok(Err(refused(&reason, 413)?));
            }
            body.extend_from_slice(&chunk);
        }
    }
    match read(&String::from_utf8_lossy(&body)) {
        Ok(posted) => Ok(Ok(posted)),
        Err(error) => Ok(Err(refused(&error.to_string(), 400)?)),
    }
}

/// `response`, with a copy of it kept at the edge under `kept_as` once it is on its way.
///
/// # Errors
///
/// When the response cannot be copied.
pub fn keep(ctx: &Context, kept_as: String, mut response: Response) -> Result<Response> {
    let kept = response.cloned()?;
    ctx.wait_until(async move {
        // What could not be kept is worked out again for whoever asks next.
        let _ = Cache::default().put(kept_as, kept).await;
    });
    Ok(response)
}

/// The key the edge keeps something fetched from elsewhere under: a URL of this origin's
/// that no route answers, so that it names the thing and not the request that wanted it,
/// and two requests wanting one thing share it. Each part is one segment, escaped, so a
/// file or a title holding a slash stays one.
///
/// # Errors
///
/// When `origin` is not one.
pub fn kept_as(origin: &str, parts: &[&str]) -> Result<String> {
    let mut key = Url::parse(origin)?;
    segmented(&mut key, parts)?;
    Ok(key.to_string())
}

/// `url` with `parts` appended to its path, each one segment.
fn segmented(url: &mut Url, parts: &[&str]) -> Result<()> {
    url.path_segments_mut()
        .map_err(|()| Error::RustError("a URL that cannot have a path".to_owned()))?
        .pop_if_empty()
        .extend(parts);
    Ok(())
}

/// A 404 under a generation, which is as permanent as the generation: what the archive
/// does not hold now it never will.
///
/// # Errors
///
/// When the runtime makes no response.
pub fn nothing(reason: &str) -> Result<Response> {
    let headers = Headers::new();
    headers.set("Content-Type", "text/plain; charset=utf-8")?;
    headers.set("Cache-Control", CACHE_CONTROL)?;
    headers.set("Access-Control-Allow-Origin", "*")?;
    Ok(Response::error(reason, 404)?.with_headers(headers))
}

/// What answers a request under a generation the archive no longer has, or has not yet: a 404
/// that says it is `not this` archive and which generation is, as the page reads it to discover
/// the archive again. Not kept: an isolate that has not yet
/// seen a new archive says so of a generation the next one will answer.
///
/// # Errors
///
/// When the runtime makes no response.
pub fn elsewhere(reason: &str) -> Result<Response> {
    refused(reason, 404)
}

/// What a request is refused with: `reason`, in words, under `status`; never kept, and
/// readable from any origin, or a page would be told only that its request failed.
///
/// # Errors
///
/// When the runtime makes no response.
pub fn refused(reason: &str, status: u16) -> Result<Response> {
    let headers = Headers::new();
    headers.set("Content-Type", "text/plain; charset=utf-8")?;
    headers.set("Cache-Control", "no-store")?;
    headers.set("Access-Control-Allow-Origin", "*")?;
    Ok(Response::error(reason, status)?.with_headers(headers))
}

/// Roughly where the reader asking is, from the edge's own view of the connection.
///
/// The map opens here when nothing better is known, and the page then sends it back as the
/// search's `at`. Two things this is not: it is not precise -- it is an ISP's egress, so it
/// is a city on a good day and another country through a VPN -- and it is not asked of the
/// browser, which would cost a permission prompt on load for a guess nobody asked for. Both
/// are survivable because of what uses it: a map opened at the wrong city is one pan away
/// from the right one, and [`Viewport::anchor`] ignores a reader who is nowhere near what
/// they are looking at.
///
/// With it, the address the connection comes from, as `address`, which a page cannot learn by
/// itself.
///
/// `no-store`, because this is the one answer here that is about whoever asked. An edge
/// cache holding one reader's city and handing it to the next is exactly the bug that keeps
/// every other route cacheable.
fn located(req: &Request) -> Result<Response> {
    let at = req.cf().and_then(worker::Cf::coordinates);
    // The edge sets it on every request it passes on; `wrangler dev` sets it too.
    let address = req.headers().get("CF-Connecting-IP")?;
    let body = match at {
        Some((lat, lon)) => json!({ "lon": lon, "lat": lat, "address": address }),
        // The edge does not always know, and a reader it cannot place is not an error: the
        // page opens on its last position or on the world, and searches without an `at`.
        None => json!({ "lon": null, "lat": null, "address": address }),
    };
    let headers = headers("application/json", None)?;
    headers.set("Cache-Control", "no-store")?;
    Ok(Response::from_bytes(body.to_string().into_bytes())?.with_headers(headers))
}

/// Which service this deployment is, as its `SERVICE` names it. A deployment that names
/// neither is misconfigured, and says so on every answer (see [`failed`]).
fn service(env: &Env) -> Result<Service> {
    let name = env
        .var(SERVICE)
        .map_err(|_| Error::RustError("this deployment sets no SERVICE".to_owned()))?
        .to_string();
    Service::named(&name).ok_or_else(|| {
        Error::RustError(format!(
            "SERVICE is {name}, which is none of tiles, places and routes"
        ))
    })
}

/// What answers a path that is not one of `service`'s routes. For the tiles, a file of the
/// map's -- a style, a sprite, a glyph range -- which [`asset`] asks `ASSETS` for. For the
/// places and the routes, which have no files, a 404 that a page on another origin may
/// read, as it may every other answer here.
async fn unrouted(service: Service, env: &Env, req: Request) -> Result<Response> {
    match service {
        Service::Tiles => asset(env, req).await,
        Service::Places | Service::Routes => refused("not found", 404),
    }
}

/// What is not a route of this Worker's own, asked of the `ASSETS` binding: a file in
/// `dist`, or a 404.
///
/// A redirect is followed here rather than handed to the browser -- the sprite's retina
/// sheet is named with a literal `@` (`icons@2x.png`), which asset serving 307s to its
/// percent-encoded form before answering, and a tile racing that extra round trip can win
/// it: a symbol layer whose icons are not yet loaded when its tile is parsed never gets
/// them, because a tile is not reparsed once a late sprite arrives.
///
/// Every answer may be read from any origin, as the routes' are: the page that draws the
/// style is served from another host, and the map fetches the style, the sprites and the
/// glyphs from there.
///
/// None of them needs a key: they are the same for every map and cost a read of `dist`. A
/// style is served by [`style`], with the paths it names made URLs that carry the key it was
/// asked with, so that a customer's map, handed a style's URL and a key, asks for the tiles
/// with that key without being told to.
async fn asset(env: &Env, req: Request) -> Result<Response> {
    let url = req.url()?;
    if route::is_style(url.path()) {
        return style(env, &url).await;
    }
    let assets = env.assets(ASSETS)?;
    let mut response = assets.fetch_request(req).await?;
    if let Some(location) = redirected(&response)? {
        response = assets.fetch(url.join(&location)?.to_string(), None).await?;
    }
    // A fetched response's headers are immutable; a copy of them is not.
    let headers = response.headers().clone();
    headers.set("Access-Control-Allow-Origin", "*")?;
    Ok(response.with_headers(headers))
}

/// A style, as [`route::restyled`] serves it: its paths made URLs on this host that carry
/// the key it was asked with.
///
/// Asked of `ASSETS` afresh, never with the request's `If-None-Match`: the tag a browser holds
/// is of the file, which is the same whatever key it is asked with, and was handed out before
/// styles were rewritten here. A 304 for it would leave the browser drawing what it kept -- a
/// style for another key, or one naming paths no map resolves. The answer carries no tag of
/// its own, so it is asked for whole each time; it is one request per map.
async fn style(env: &Env, url: &Url) -> Result<Response> {
    let mut response = env.assets(ASSETS)?.fetch(url.to_string(), None).await?;
    let headers = response.headers().clone();
    headers.set("Access-Control-Allow-Origin", "*")?;
    if response.status_code() != 200 {
        return Ok(response.with_headers(headers));
    }
    let origin = url.origin().ascii_serialization();
    let key = admission::key(url);
    let style = route::restyled(&response.text().await?, &origin, key.as_ref()).map_err(failure)?;
    // The file's tag, date and length are not this answer's, which differs by key; and its
    // body is read decoded, so whatever encoding it was sent in is not this one's either.
    for stale in [
        "ETag",
        "Last-Modified",
        "Content-Length",
        "Content-Encoding",
    ] {
        headers.delete(stale)?;
    }
    Ok(Response::from_bytes(style.into_bytes())?.with_headers(headers))
}

/// Where a redirect answer points, for a 3xx with a `Location`; `None` for anything else.
fn redirected(response: &Response) -> Result<Option<String>> {
    if !(300..400).contains(&response.status_code()) {
        return Ok(None);
    }
    response.headers().get("Location")
}

/// The Worker's entry point, which hands every request to [`handle`]. Left out without the
/// `entry` feature, for a Worker that has an entry point of its own.
#[cfg(feature = "entry")]
#[worker::event(fetch)]
async fn fetch(req: Request, env: Env, ctx: Context) -> Result<Response> {
    handle(req, env, ctx).await
}

/// What the service this deployment is answers `req` with: every route of its own, a 404 for
/// any other, and a failure as [`failed`] says it. A Worker with routes to add answers those
/// and hands every other request here.
///
/// # Errors
///
/// When the runtime makes no response.
pub async fn handle(req: Request, env: Env, ctx: Context) -> Result<Response> {
    match answer(req, env, ctx).await {
        Ok(response) => Ok(response),
        Err(error) => failed(&error),
    }
}

/// What a failure answers with, for every failure above: the reason, a status that says the
/// Worker is up and what it serves is not, and no caching of either.
///
/// Returning the error instead would have the runtime answer a bare 500 with an empty body,
/// which is the same answer for a bucket that holds no archive, an archive that will not
/// open and a tile that will not render. The messages those failures carry -- "there is no
/// switzerland.pmtiles in the bucket" -- are the whole diagnosis, and are worth more on the
/// response than in a log nobody is tailing yet. They name a bucket key, which `wrangler.toml`
/// names too; nothing here is a secret.
///
/// 503 rather than 500 because the archive is the usual reason and a new one can be uploaded
/// without touching the Worker; `no-store` because a failure that outlived its cause would be
/// answered from the edge long after the upload that fixed it.
///
/// # Errors
///
/// When the runtime makes no response.
pub fn failed(error: &Error) -> Result<Response> {
    console_error!("{error}");
    refused(&error.to_string(), 503)
}

/// A failure of the archive or the gazetteer, as the runtime's error, with every cause in
/// the message: the outermost error names the kind of failure ("i/o error") and the reason
/// is further down the chain, which `to_string` alone leaves out.
#[must_use]
pub fn failure(error: impl std::error::Error) -> Error {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(inner) = cause {
        message.push_str(": ");
        message.push_str(&inner.to_string());
        cause = inner.source();
    }
    Error::RustError(message)
}

async fn answer(req: Request, env: Env, ctx: Context) -> Result<Response> {
    let url = req.url()?;
    let service = service(&env)?;
    let route = route::route(url.path()).filter(|route| route.service() == service);
    let Some(route) = route else {
        return unrouted(service, &env, req).await;
    };
    if req.method() == Method::Options {
        return permitted();
    }
    // Before anything else is asked, the cache included: a request its key does not let in
    // costs nothing. A file of the map's, above, needs no key (see `asset`).
    if let Some(refusal) = admission::refused(&req, &url, &env, &ctx).await? {
        return Ok(refusal);
    }
    if matches!(route, Route::Where) {
        // Before the cache is even asked: this is the one answer that is about whoever is
        // asking, so it is never stored and there is nothing here to find.
        return located(&req);
    }
    if matches!(route, Route::Tours { .. }) {
        return routes::tours(&env, req, &route).await;
    }
    // What the edge keeps an answer under: its URL without the key, so that every customer's
    // request for a tile is answered from one copy of it. All but a tile description, which
    // names the key it was asked with in the URL of its tiles, and so is kept with the key.
    let kept_as = match route {
        Route::TileJson { .. } => url.to_string(),
        _ => api_key::without_key(url.as_str()).into_owned(),
    };
    if let Some(hit) = cached(&req, &kept_as).await? {
        return Ok(hit);
    }
    let origin = url.origin().ascii_serialization();
    if matches!(route, Route::SearchJson) {
        // The way in to the gazetteer, which is not cached for the same reason the tiles'
        // is not: it is what changes when the archive does.
        let gazetteer = current::<Gazetteer>(&env).await?;
        let description =
            route::searchjson(&origin, &gazetteer.generation, gazetteer.index.entries());
        let headers = headers("application/json", None)?;
        headers.set("Cache-Control", "no-store")?;
        return Ok(Response::from_bytes(description.into_bytes())?.with_headers(headers));
    }
    if matches!(
        route,
        Route::ItemsJson | Route::Item { .. } | Route::Picture { .. }
    ) {
        return itemized(&env, &ctx, kept_as, &route, &origin).await;
    }
    if route.service() == Service::Routes {
        return routes::answer(&env, &ctx, kept_as, &route, &url, &origin).await;
    }
    if matches!(
        route,
        Route::Search { .. } | Route::Here { .. } | Route::Around { .. } | Route::Within { .. }
    ) {
        return searched(&env, &ctx, kept_as, &route, &url, &origin).await;
    }
    let key = admission::key(&url);
    let Some(generation) = route.generation() else {
        return latest(&env, &origin, key.as_ref()).await;
    };
    let opened = holding::<Opened>(&env, generation).await?;
    if generation != opened.generation {
        return elsewhere(&format!(
            "not this archive: its generation is {}, so its tiles are under /{}/",
            opened.generation, opened.generation
        ));
    }
    let response = match route {
        Route::Latest
        | Route::SearchJson
        | Route::Search { .. }
        | Route::Here { .. }
        | Route::Around { .. }
        | Route::Within { .. }
        | Route::ItemsJson
        | Route::Item { .. }
        | Route::Picture { .. }
        | Route::Where
        | Route::RoutesJson
        | Route::Route { .. }
        | Route::Tours { .. }
        | Route::Circuit { .. } => {
            unreachable!("answered above")
        }
        Route::TileJson { .. } => {
            let description = route::tilejson(
                &opened.metadata,
                &origin,
                &opened.generation,
                opened.archive.to(),
                key.as_ref(),
            )
            .map_err(failure)?;
            Response::from_bytes(description.into_bytes())?
                .with_headers(headers("application/json", None)?)
        }
        Route::Tile { coord, .. } => tiled(&opened.archive, coord).await?,
    };
    keep(&ctx, kept_as, response)
}

/// What answers the permission a browser asks, with an `OPTIONS` that carries no key and no
/// token, before it sends a page's request to another origin with a reader's token or a JSON
/// body: it may, on every route. Nothing is looked at and nothing is served.
///
/// # Errors
///
/// When the runtime makes no response.
pub fn permitted() -> Result<Response> {
    let headers = Headers::new();
    headers.set("Access-Control-Allow-Origin", "*")?;
    headers.set("Access-Control-Allow-Methods", "GET, POST")?;
    headers.set(
        "Access-Control-Allow-Headers",
        "Authorization, Content-Type",
    )?;
    headers.set("Access-Control-Max-Age", "86400")?;
    Ok(Response::empty()?.with_status(204).with_headers(headers))
}

/// What the edge keeps under `key`, in an encoding `req` accepts, to be answered as it is.
///
/// The edge answers a lookup in the encodings the lookup accepts, and one made with `key`
/// alone accepts none: a tile, kept gzipped as [`tiled`] sends it, would come back
/// decompressed and its `Content-Encoding` gone, and leave that way, since a vector tile is
/// not a type the edge compresses on its way to a reader as it does JSON -- the world's
/// tile is 658 KB gzipped and 3.9 MB not. Asked with `req`'s `Accept-Encoding`, a hit comes
/// back encoded and, its body unread, is passed through as it is; and the edge decompresses
/// it for a reader that takes no gzip, as it does a miss.
///
/// That header and no other: `req`'s `Range` or `If-None-Match` would have the edge answer
/// a part or a 304 of what it keeps, which no route here answers on a miss.
///
/// # Errors
///
/// When `key` is no URL, or the edge cannot be asked.
pub async fn cached(req: &Request, key: &str) -> Result<Option<Response>> {
    let asking = Headers::new();
    if let Some(accepted) = req.headers().get("Accept-Encoding")? {
        asking.set("Accept-Encoding", &accepted)?;
    }
    let mut init = RequestInit::new();
    init.with_headers(asking);
    Cache::default()
        .get(&Request::new_with_init(key, &init)?, false)
        .await
}

/// The tiles' way in: a redirect to the archive's current tile description, carrying on
/// `key`, the key it was asked with. The one answer of theirs that must not be cached: it is
/// what changes when the archive does.
async fn latest(env: &Env, origin: &str, key: Option<&ApiKey>) -> Result<Response> {
    let opened = current::<Opened>(env).await?;
    let headers = Headers::new();
    let description = format!("{origin}/{}/tiles.json", opened.generation);
    headers.set("Location", &api_key::with_key(&description, key))?;
    headers.set("Cache-Control", "no-store")?;
    headers.set("Access-Control-Allow-Origin", "*")?;
    Ok(Response::empty()?.with_status(302).with_headers(headers))
}

/// One tile of an archive, as a response.
///
/// The archive stores its tiles compressed, so the bytes go out as they are with the
/// encoding named on the response and `EncodeBody::Manual` to stop the runtime compressing
/// what is already compressed.
///
/// # Errors
///
/// When the archive cannot be read.
pub async fn tiled<S: AsyncReadAt>(
    archive: &AsyncArchive<S>,
    coord: arpentry_pmtiles::TileCoord,
) -> Result<Response> {
    let tile = archive.tile(coord).await.map_err(failure)?;
    let Some(bytes) = tile else {
        // Nothing there: a tile of no layers, which is no bytes, and a 200 so that the edge
        // keeps it; a 204 is never cached.
        return Ok(
            Response::empty()?.with_headers(headers("application/vnd.mapbox-vector-tile", None)?)
        );
    };
    let encoding = match archive.header().tile_compression {
        Compression::Gzip => Some("gzip"),
        _ => None,
    };
    Ok(Response::from_bytes(bytes)?
        .with_headers(headers("application/vnd.mapbox-vector-tile", encoding)?)
        .with_encode_body(EncodeBody::Manual))
}

/// The headers every answer carries: its type, its encoding when it is compressed, a
/// year of caching, and leave for any origin to read it.
///
/// # Errors
///
/// When a value is one no header holds.
pub fn headers(content_type: &str, encoding: Option<&str>) -> Result<Headers> {
    let headers = Headers::new();
    headers.set("Content-Type", content_type)?;
    if let Some(encoding) = encoding {
        headers.set("Content-Encoding", encoding)?;
    }
    headers.set("Cache-Control", CACHE_CONTROL)?;
    headers.set("Access-Control-Allow-Origin", "*")?;
    Ok(headers)
}
