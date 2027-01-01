//! `/around` and `/within`: what is around a point or in an area, and what Wikidata and
//! Wikipedia say of it.
//!
//! Three sources answer them, at three speeds. The gazetteer says what is there -- the
//! schools, the museums, the peaks, the places -- from shards an isolate usually holds.
//! The items archive says what Wikidata does of each, a block read apiece. Both are archives
//! in the bucket and answer in milliseconds. Wikipedia says the rest, the history and the
//! description in full, and is asked live: an article a request, a few hundred
//! milliseconds each, several at once.
//!
//! So the answer is a stream of lines of JSON, each whole, the fast part first:
//!
//! ```text
//! {"around": {...}, "places": [...], "items": {"Q72": {...}}, "articles": 3}
//! {"article": {"language": "fr", "title": "...", "sections": [...], "subjectOf": [0], ...}}
//! {"missing": {"language": "de", "title": "...", "reason": "...", "namesakeOf": [4]}}
//! {"article": {...}}
//! ```
//!
//! The two routes differ only in the first line: what was asked -- `around` a point, with
//! each place's distance from it, or `within` an area -- and the order the places come in,
//! the nearest first around a point and the most prominent first in an area, which has no
//! point to be near (`Index::within` has why).
//!
//! A page draws the places from the first line at once and fills each in as its article
//! arrives, in the order they arrive rather than the order asked. `articles` says how many
//! lines follow, so a stream cut short is told from one that is finished. An article says
//! which places it describes by their position in `places`: `subjectOf` the places it is
//! about, `namesakeOf` those named after it -- the street named after a person, which is
//! where most of a town's history is written down -- and `relatedTo` those where what it
//! is about is, with how: `{"place": 0, "relation": "location"}` for a festival held in a
//! town that no feature of the map links to.
//!
//! An article is kept at the edge for a week, by its edition and title, so a second reader
//! of the neighbourhood, or of a neighbourhood overlapping it, asks Wikipedia nothing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use arpentry_search::Answer;
use arpentry_wikidata::{Item, Relation};
use futures_util::{StreamExt, future, stream};
use serde_json::{Map, Value, json};
use worker::{Cache, Env, Error, Fetch, Headers, Request, RequestInit, Response, Result, Url};

use crate::route::{self, Selection};
use crate::serve::{self, Described, Gazetteer};
use crate::wikipedia::{self, Page, Tie};

/// How many articles are asked for at once: the requests a Worker may have waiting for an
/// answer at one time. A seventh would wait for one of the six anyway.
pub const CONNECTIONS: usize = 6;

/// How many of the items related to a place -- the festival held in a town -- have their
/// article read, the most widely written about first: a town's first few say what happens
/// there, and more would leave no room for the next place's own.
const RELATED: usize = 3;

/// A week, for an article: Wikipedia is edited every day, but a neighbourhood's history
/// does not change by the week, and a reader is shown which revision they are reading.
const ARTICLE_CACHE_CONTROL: &str = "public, max-age=604800";

/// An hour, for the whole answer, in the reader's browser: it is what the gazetteer, the
/// items and Wikipedia said when it was asked, and the last two change under a generation.
const ANSWER_CACHE_CONTROL: &str = "public, max-age=3600";

/// What `/around` answers: the places nearest a point, each with how far it is, and what
/// is said of them.
pub(crate) async fn around(
    env: &Env,
    gazetteer: &Gazetteer,
    url: &Url,
    origin: &str,
) -> Result<Response> {
    let asked = route::surrounded(url.query_pairs());
    let chosen = &asked.selection;
    let found = gazetteer
        .index
        .around(asked.point(), asked.reach(), &chosen.kinds, chosen.limit)
        .await
        .map_err(serve::failure)?;
    let [x, y] = asked.point();
    let places = found.iter().map(|place| {
        let mut placed = serve::answered(place);
        let apart = (place.point()[0] - x).hypot(place.point()[1] - y);
        if let Value::Object(fields) = &mut placed {
            fields.insert(
                "distance".to_owned(),
                json!(asked.on_the_ground(apart).round()),
            );
        }
        placed
    });
    let what = json!({ "around": { "lon": asked.lon, "lat": asked.lat, "radius": asked.radius } });
    told(env, what, &found, places.collect(), chosen, origin).await
}

/// What `/within` answers: the most prominent places in an area, and what is said of them.
/// An area that is not one holds nothing, and is answered with no places.
pub(crate) async fn within(
    env: &Env,
    gazetteer: &Gazetteer,
    url: &Url,
    origin: &str,
) -> Result<Response> {
    let asked = route::bounded(url.query_pairs());
    let chosen = &asked.selection;
    let found = match asked.rect() {
        Some(area) => gazetteer
            .index
            .within(area, &chosen.kinds, chosen.limit)
            .await
            .map_err(serve::failure)?,
        None => Vec::new(),
    };
    let places = found.iter().map(serve::answered).collect();
    let what = json!({ "within": { "bbox": asked.bbox } });
    told(env, what, &found, places, chosen, origin).await
}

/// The answer as it is streamed: `what` was asked and the `places` found, as the first
/// line lists them, with their items; then each article as it arrives.
///
/// What fails before the stream begins -- the gazetteer, the items archive -- fails the
/// request, as it does every other route. What fails after is an article, and is a
/// `missing` line rather than a failure: the reader still has the places and every other
/// article.
async fn told(
    env: &Env,
    what: Value,
    found: &[Answer],
    places: Vec<Value>,
    chosen: &Selection,
    origin: &str,
) -> Result<Response> {
    let mut items = described(env, found).await?;
    let wanted = articles(env, found, &mut items, chosen).await?;
    let mut head = what;
    if let Value::Object(fields) = &mut head {
        fields.insert("places".to_owned(), Value::Array(places));
        fields.insert(
            "items".to_owned(),
            items
                .iter()
                .map(|(number, item)| (format!("Q{number}"), item.json()))
                .collect::<Map<_, _>>()
                .into(),
        );
        fields.insert("articles".to_owned(), json!(wanted.len()));
    }
    let (env, origin) = (env.clone(), origin.to_owned());
    let articles = stream::iter(wanted)
        .map(move |wanted| read(env.clone(), origin.clone(), wanted))
        .buffer_unordered(CONNECTIONS);
    let body = stream::once(future::ready(head))
        .chain(articles)
        .map(|line| Ok::<_, Error>(lined(&line)));

    let headers = Headers::new();
    headers.set("Content-Type", "application/x-ndjson; charset=utf-8")?;
    headers.set("Cache-Control", ANSWER_CACHE_CONTROL)?;
    headers.set("Access-Control-Allow-Origin", "*")?;
    Ok(Response::from_stream(body)?.with_headers(headers))
}

/// What the items archive holds of every item the places link to: each one's own, and its
/// brand's, operator's, network's and namesake's. Asked of the archive as it is now, since
/// the URL names the gazetteer's generation and not the items'.
///
/// None when this deployment serves no items, which is a working deployment: the places
/// still come, and an article is still read where a feature is tagged with one.
///
/// # Errors
///
/// When the items archive cannot be read.
pub async fn described(env: &Env, places: &[Answer]) -> Result<BTreeMap<u64, Item>> {
    if env.var(serve::ITEMS_KEY).is_err() {
        return Ok(BTreeMap::new());
    }
    let described = serve::current::<Described>(env).await?;
    read_items(&described, places.iter().flat_map(linked)).await
}

/// The records the archive holds of these items, several read at once.
async fn read_items(
    described: &Described,
    numbers: impl IntoIterator<Item = u64>,
) -> Result<BTreeMap<u64, Item>> {
    let numbers: BTreeSet<u64> = numbers.into_iter().collect();
    let read: Vec<_> = stream::iter(numbers)
        .map(|number| {
            let items = &described.items;
            async move { items.get(number).await.map(|item| (number, item)) }
        })
        .buffer_unordered(CONNECTIONS)
        .collect()
        .await;
    let mut items = BTreeMap::new();
    for found in read {
        if let (number, Some(item)) = found.map_err(serve::failure)? {
            items.insert(number, item);
        }
    }
    Ok(items)
}

/// Every item a place links to.
fn linked(place: &Answer) -> impl Iterator<Item = u64> + '_ {
    let ids = &place.details().identifiers;
    ids.wikidata
        .into_iter()
        .chain(ids.brand.iter().copied())
        .chain(ids.operator.iter().copied())
        .chain(ids.network.iter().copied())
        .chain(ids.etymology.iter().copied())
}

/// What an article is read for: a place, by its position in the answer, or an item related
/// to the place's own -- the festival held in a town, which no feature of the map links to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pick {
    Place(usize),
    Related {
        place: usize,
        item: u64,
        relation: Relation,
    },
}

/// The articles to read about the places, at most as many as were asked: each place in turn,
/// the first places' first, and after each the first few items related to its own.
///
/// The records of the related items picked are read here, as many as there may be
/// articles, since their articles' titles are in them.
///
/// # Errors
///
/// When the items archive cannot be read.
pub async fn articles(
    env: &Env,
    places: &[Answer],
    items: &mut BTreeMap<u64, Item>,
    chosen: &Selection,
) -> Result<Vec<Wanted>> {
    let mut seen = HashSet::new();
    let picks: Vec<Pick> = prominent(places, items)
        .into_iter()
        .filter(|pick| seen.insert(*pick))
        .collect();
    if env.var(serve::ITEMS_KEY).is_ok() {
        let mut numbers = BTreeSet::new();
        for pick in &picks {
            if let Pick::Related { item, .. } = pick
                && !items.contains_key(item)
                && numbers.len() < chosen.articles
            {
                numbers.insert(*item);
            }
        }
        let described = serve::current::<Described>(env).await?;
        items.extend(read_items(&described, numbers).await?);
    }
    Ok(wanted(places, items, chosen, &picks))
}

/// The article of one `pick`, if it has one: its place's own, or the related item's,
/// whose record is read here when it is not among `items` yet.
///
/// # Errors
///
/// When the items archive cannot be read.
pub async fn article(
    env: &Env,
    places: &[Answer],
    items: &mut BTreeMap<u64, Item>,
    chosen: &Selection,
    pick: Pick,
) -> Result<Option<Wanted>> {
    if let Pick::Related { item, .. } = pick
        && !items.contains_key(&item)
        && env.var(serve::ITEMS_KEY).is_ok()
    {
        let described = serve::current::<Described>(env).await?;
        items.extend(read_items(&described, [item]).await?);
    }
    let one = Selection {
        articles: 1,
        ..chosen.clone()
    };
    Ok(wanted(places, items, &one, &[pick]).pop())
}

/// Each place in turn, and after each the first [`RELATED`] items related to its own.
fn prominent(places: &[Answer], items: &BTreeMap<u64, Item>) -> Vec<Pick> {
    let mut picks = Vec::new();
    for (index, place) in places.iter().enumerate() {
        picks.push(Pick::Place(index));
        let own = place
            .details()
            .identifiers
            .wikidata
            .and_then(|number| items.get(&number));
        for related in own.into_iter().flat_map(|item| &item.related).take(RELATED) {
            picks.push(Pick::Related {
                place: index,
                item: related.item,
                relation: related.relation,
            });
        }
    }
    picks
}

/// An article to ask Wikipedia for, and the places it describes.
#[derive(Debug)]
pub struct Wanted {
    pub language: String,
    pub title: String,
    /// The item it is the article of, when one is known.
    pub item: Option<u64>,
    /// The places it is about, by their position in the answer.
    pub subject_of: Vec<usize>,
    /// The places named after what it is about.
    pub namesake_of: Vec<usize>,
    /// The places where what it is about is, and how: the town a festival is held in.
    pub related_to: Vec<(usize, Relation)>,
}

impl Wanted {
    /// How the article bears on the places it was asked for: about one of them, about
    /// whom one is named after, or about what is at one.
    #[must_use]
    pub fn tie(&self) -> Tie {
        match (self.subject_of.is_empty(), self.namesake_of.is_empty()) {
            (false, _) => Tie::Subject,
            (true, false) => Tie::Namesake,
            (true, true) => self
                .related_to
                .first()
                .map_or(Tie::Subject, |&(_, relation)| Tie::Related(relation)),
        }
    }

    /// The places it was asked for, by their position in the answer.
    pub fn places(&self) -> impl Iterator<Item = usize> + '_ {
        self.subject_of
            .iter()
            .chain(&self.namesake_of)
            .copied()
            .chain(self.related_to.iter().map(|&(at, _)| at))
    }
}

/// The articles of the `picks`, in their order, at most as many as were asked: for a
/// place, its own and the article of whom or what it is named after; for a related item,
/// its own.
///
/// A place's own article is its item's, in the edition [`wikipedia::chosen`] picks, or,
/// for a place whose item the archive does not hold or holds no article of, the one its
/// feature is tagged with. A brand's, an operator's or a network's is not read: Migros is
/// not what a reader asks about a neighbourhood, and twenty of its shops would ask for it
/// twenty times. Its item, with its description and logo, is in the first line.
///
/// One article describing several places is asked for once.
fn wanted(
    places: &[Answer],
    items: &BTreeMap<u64, Item>,
    chosen: &Selection,
    picks: &[Pick],
) -> Vec<Wanted> {
    let mut wanted: Vec<Wanted> = Vec::new();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    let mut want = |language: &str, title: &str, item: Option<u64>, place: usize, tie| {
        let key = (language.to_owned(), title.to_owned());
        let index = match at.get(&key) {
            Some(&index) => index,
            None if wanted.len() < chosen.articles => {
                at.insert(key, wanted.len());
                wanted.push(Wanted {
                    language: language.to_owned(),
                    title: title.to_owned(),
                    item,
                    subject_of: Vec::new(),
                    namesake_of: Vec::new(),
                    related_to: Vec::new(),
                });
                wanted.len() - 1
            }
            None => return,
        };
        let wanted = &mut wanted[index];
        match tie {
            Tie::Subject => wanted.subject_of.push(place),
            Tie::Namesake => wanted.namesake_of.push(place),
            Tie::Related(relation) => wanted.related_to.push((place, relation)),
        }
    };
    for &pick in picks {
        let (Pick::Place(index) | Pick::Related { place: index, .. }) = pick;
        let Some(place) = places.get(index) else {
            continue;
        };
        let ids = &place.details().identifiers;
        let local = ids
            .wikipedia
            .as_ref()
            .map(|article| article.language.as_str());
        let article_of = |number: u64| {
            let item = items.get(&number)?;
            wikipedia::chosen(&item.articles, &chosen.languages, local)
        };
        if let Pick::Related { item, relation, .. } = pick {
            if let Some(article) = article_of(item) {
                want(
                    &article.language,
                    &article.text,
                    Some(item),
                    index,
                    Tie::Related(relation),
                );
            }
            continue;
        }
        match ids.wikidata.and_then(article_of) {
            Some(article) => want(
                &article.language,
                &article.text,
                ids.wikidata,
                index,
                Tie::Subject,
            ),
            None => {
                if let Some(tagged) = ids
                    .wikipedia
                    .as_ref()
                    .filter(|tagged| wikipedia::is_edition(&tagged.language))
                {
                    want(
                        &tagged.language,
                        &tagged.title,
                        ids.wikidata,
                        index,
                        Tie::Subject,
                    );
                }
            }
        }
        for &namesake in &ids.etymology {
            if let Some(article) = article_of(namesake) {
                want(
                    &article.language,
                    &article.text,
                    Some(namesake),
                    index,
                    Tie::Namesake,
                );
            }
        }
    }
    wanted
}

/// The line an article is answered with: the article and the places it describes, or why
/// it is not there.
async fn read(env: Env, origin: String, wanted: Wanted) -> Value {
    let (key, mut line) = match page(&env, &origin, &wanted.language, &wanted.title).await {
        Ok(Some(Value::Object(page))) => ("article", page),
        Ok(_) => (
            "missing",
            reason(&wanted, "Wikipedia has no article of this title"),
        ),
        Err(error) => ("missing", reason(&wanted, &error.to_string())),
    };
    line.insert(
        "item".to_owned(),
        json!(wanted.item.map(|number| format!("Q{number}"))),
    );
    for (relation, places) in [
        ("subjectOf", &wanted.subject_of),
        ("namesakeOf", &wanted.namesake_of),
    ] {
        if !places.is_empty() {
            line.insert(relation.to_owned(), json!(places));
        }
    }
    if !wanted.related_to.is_empty() {
        let related = wanted
            .related_to
            .iter()
            .map(|&(place, relation)| json!({ "place": place, "relation": relation.name() }));
        line.insert("relatedTo".to_owned(), related.collect());
    }
    json!({ key: line })
}

fn reason(wanted: &Wanted, reason: &str) -> Map<String, Value> {
    let mut missing = Map::new();
    missing.insert("language".to_owned(), json!(wanted.language));
    missing.insert("title".to_owned(), json!(wanted.title));
    missing.insert("reason".to_owned(), json!(reason));
    missing
}

/// An article as [`Page::json`] renders it, from the edge when it was read in the last
/// week and from Wikipedia otherwise. `None` when Wikipedia has no article of the title.
///
/// What Wikipedia does not have is not kept: an article is written faster than a week, and
/// asking again for a title nobody links to costs nothing, since nobody asks.
///
/// # Errors
///
/// When Wikipedia does not answer, or not with an article's text.
pub async fn page(env: &Env, origin: &str, language: &str, title: &str) -> Result<Option<Value>> {
    let Some(upstream) = wikipedia::extract_url(language, title) else {
        return Ok(None);
    };
    let key = serve::kept_as(origin, &["wikipedia", language, title])?;
    let cache = Cache::default();
    if let Some(mut hit) = cache.get(key.as_str(), false).await? {
        return serde_json::from_str(&hit.text().await?)
            .map(Some)
            .map_err(serve::failure);
    }

    let asking = Headers::new();
    asking.set("User-Agent", &serve::user_agent(env, origin))?;
    let mut init = RequestInit::new();
    init.with_headers(asking);
    let mut fetched = Fetch::Request(Request::new_with_init(&upstream, &init)?)
        .send()
        .await?;
    if fetched.status_code() != 200 {
        return Err(Error::RustError(format!(
            "Wikipedia answered {}",
            fetched.status_code()
        )));
    }
    let answer: Value = serde_json::from_str(&fetched.text().await?).map_err(serve::failure)?;
    let Some(page) = Page::from_api(language, &answer) else {
        return Ok(None);
    };
    let rendered = page.json();
    let headers = Headers::new();
    headers.set("Content-Type", "application/json")?;
    headers.set("Cache-Control", ARTICLE_CACHE_CONTROL)?;
    let kept = Response::from_bytes(rendered.to_string().into_bytes())?.with_headers(headers);
    // Awaited rather than handed to `wait_until`: the stream is still open, so the request
    // is still alive, and the put is the edge's and costs no request to Wikipedia.
    let _ = cache.put(key.as_str(), kept).await;
    Ok(Some(rendered))
}

/// A line of the stream: one value, whole, and the newline that ends it.
#[must_use]
pub fn lined(value: &Value) -> Vec<u8> {
    let mut line = value.to_string().into_bytes();
    line.push(b'\n');
    line
}
