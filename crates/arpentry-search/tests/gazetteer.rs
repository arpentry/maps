//! The gazetteer as a reader meets it: build an archive, type into it, read the answers.
//!
//! These are the questions `docs/search.md` asks of the design -- which Springfield goes
//! first, whether `Tokyo` is findable from Lausanne, whether `rue du village` resolves to
//! the local one -- asked of the code.

use arpentry_search::{
    Category, Details, Entry, Hours, Identifiers, Index, Kind, Query, Rect, Viewport, build,
    rebuild,
};

/// Web Mercator metres, near enough for a test that only compares distances.
const LAUSANNE: [f64; 2] = [742_000.0, 5_862_000.0];
const GENEVA: [f64; 2] = [683_000.0, 5_808_000.0];
const ZURICH: [f64; 2] = [951_000.0, 6_003_000.0];
const TOKYO: [f64; 2] = [15_557_000.0, 4_257_000.0];
/// Lausanne's neighbours, by where they lie from it.
const PULLY: [f64; 2] = [LAUSANNE[0] + 5_000.0, LAUSANNE[1] - 2_000.0];
const MORGES: [f64; 2] = [LAUSANNE[0] - 18_000.0, LAUSANNE[1] - 3_000.0];
const VEVEY: [f64; 2] = [LAUSANNE[0] + 30_000.0, LAUSANNE[1] - 12_000.0];

/// The zoom the map first writes each kind of name at, which is what prominence means.
const COUNTRY: u8 = 3;
const CITY: u8 = 8;
const STREET: u8 = 16;
const POI: u8 = 15;

fn entry(names: &[&str], point: [f64; 2], kind: Kind, prominence: u8, locality: &str) -> Entry {
    Entry {
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        point,
        kind,
        prominence,
        locality: (!locality.is_empty()).then(|| locality.to_owned()),
        feature: 1,
        details: Details::default(),
    }
}

/// A gazetteer of a handful of Swiss places, plus one on the other side of the world.
fn swiss() -> Vec<Entry> {
    vec![
        entry(
            &["Suisse", "Schweiz", "Svizzera"],
            GENEVA,
            Kind::Place,
            COUNTRY,
            "",
        ),
        entry(&["Tokyo", "東京"], TOKYO, Kind::Place, COUNTRY, ""),
        entry(
            &["Genève", "Genf", "Ginevra", "Geneva"],
            GENEVA,
            Kind::Place,
            CITY,
            "",
        ),
        entry(&["Lausanne"], LAUSANNE, Kind::Place, CITY, ""),
        entry(&["Zürich"], ZURICH, Kind::Place, CITY, ""),
        // The same street name in three places: the case the whole design is about.
        entry(&["Hauptstrasse"], ZURICH, Kind::Street, STREET, "Zürich"),
        entry(
            &["Hauptstrasse"],
            [ZURICH[0] + 40_000.0, ZURICH[1]],
            Kind::Street,
            STREET,
            "Wädenswil",
        ),
        entry(
            &["Rue du Village"],
            LAUSANNE,
            Kind::Street,
            STREET,
            "Lausanne",
        ),
        entry(&["Rue du Village"], GENEVA, Kind::Street, STREET, "Genève"),
        entry(
            &["Rue de la Gare"],
            LAUSANNE,
            Kind::Street,
            STREET,
            "Lausanne",
        ),
        entry(
            &["Matterhorn", "Cervin"],
            ZURICH,
            Kind::Natural,
            10,
            "Zermatt",
        ),
        // A pizzeria is the least prominent thing a map writes, and the case the tiers used
        // to get wrong: nobody zooms out to a country to look for one, but plenty of people
        // are zoomed out to a country when they think of one.
        entry(&["Pizzeria Napoli"], LAUSANNE, Kind::Poi, POI, "Lausanne"),
        entry(&["Pizzeria Roma"], ZURICH, Kind::Poi, POI, "Zürich"),
        // One pizzeria name in four towns around the lake, as OpenStreetMap has it: nothing
        // in the name says where, and only the municipality does.
        entry(
            &["10' Dieci"],
            [LAUSANNE[0] - 2_000.0, LAUSANNE[1] + 1_000.0],
            Kind::Poi,
            POI,
            "Lausanne",
        ),
        entry(&["10' Dieci"], PULLY, Kind::Poi, POI, "Pully"),
        entry(&["10' Dieci"], MORGES, Kind::Poi, POI, "Morges"),
        entry(&["Dieci"], VEVEY, Kind::Poi, POI, "Vevey"),
        entry(&["Pully"], PULLY, Kind::Place, 10, "Pully"),
        entry(&["Morges"], MORGES, Kind::Place, 10, "Morges"),
        entry(&["Vevey"], VEVEY, Kind::Place, 11, "Vevey"),
        // A street named after a town, in another town: the reading of a query as a name
        // and a place must not take it apart.
        entry(
            &["Route de Lausanne"],
            [GENEVA[0] + 1_000.0, GENEVA[1] + 2_000.0],
            Kind::Street,
            9,
            "Genève",
        ),
        entry(
            &["Route de Berne"],
            [LAUSANNE[0] + 1_000.0, LAUSANNE[1]],
            Kind::Street,
            9,
            "Lausanne",
        ),
        entry(&["Rue de Lausanne"], MORGES, Kind::Street, 9, "Morges"),
    ]
}

/// Builds a gazetteer and hands back its bytes, which are an `AsyncReadAt` that answers at
/// once -- the same reader a file or an object in a bucket is read through.
fn archive(entries: Vec<Entry>) -> Vec<u8> {
    archive_with(entries, Vec::new())
}

/// The same, with the landmarks among them as the world knows them.
fn archive_with(entries: Vec<Entry>, landmarks: Vec<Entry>) -> Vec<u8> {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let path = directory.path().join("places.gazetteer");
    build(entries, landmarks, &path).expect("a gazetteer");
    std::fs::read(&path).expect("the gazetteer's bytes")
}

async fn answers(bytes: &[u8], typed: &str, at: [f64; 2], zoom: u8) -> Vec<String> {
    seen_from(bytes, typed, Viewport::new(at, zoom)).await
}

async fn seen_from(bytes: &[u8], typed: &str, viewport: Viewport) -> Vec<String> {
    let index = Index::open(bytes.to_vec())
        .await
        .expect("an open gazetteer");
    let query = Query::new(typed, viewport);
    index
        .search(&query)
        .await
        .expect("an answer")
        .iter()
        .map(|answer| match answer.locality() {
            Some(locality) => format!("{}, {locality}", answer.name()),
            None => answer.name().to_owned(),
        })
        .collect()
}

#[tokio::test]
async fn the_nearer_hauptstrasse_goes_first() {
    let bytes = archive(swiss());
    // Typed from Zürich, which is what tells the two apart: nothing else does.
    let found = answers(&bytes, "hauptstr", ZURICH, 14).await;
    assert_eq!(
        found,
        ["Hauptstrasse, Zürich", "Hauptstrasse, Wädenswil"],
        "an answer has to carry its locality, or a reader cannot choose"
    );
}

#[tokio::test]
async fn rue_du_village_resolves_to_the_local_one() {
    let bytes = archive(swiss());
    let from_lausanne = answers(&bytes, "rue du village", LAUSANNE, 14).await;
    assert_eq!(from_lausanne.first().unwrap(), "Rue du Village, Lausanne");

    let from_geneva = answers(&bytes, "rue du village", GENEVA, 14).await;
    assert_eq!(from_geneva.first().unwrap(), "Rue du Village, Genève");
}

#[tokio::test]
async fn tokyo_is_findable_from_lausanne() {
    // The point of the tiers: a name the map writes at zoom 3 is in the tier every reader
    // reads, so it is found without reading Japan's shard.
    let bytes = archive(swiss());
    let found = answers(&bytes, "tokyo", LAUSANNE, 12).await;
    assert_eq!(found, ["Tokyo"]);
}

#[tokio::test]
async fn a_name_under_the_reader_is_found_however_far_out_they_are_zoomed() {
    // What `docs/search.md` §4 used to get wrong. The tiers a query read were chosen by its
    // zoom, so a reader looking at their whole country was told nothing about the pizzeria
    // down their street -- and told everything about it one zoom later. Prominence still
    // decides which tier holds an entry; it no longer decides whether the entry is read.
    let bytes = archive(swiss());

    for zoom in [4, 7, 11, 12, 16] {
        assert_eq!(
            answers(&bytes, "pizzeria", LAUSANNE, zoom).await.first(),
            Some(&"Pizzeria Napoli, Lausanne".to_owned()),
            "the nearest pizzeria, at zoom {zoom}"
        );
    }

    // The same for a city name, which used to vanish above the zoom the map labels it at.
    assert_eq!(answers(&bytes, "zurich", ZURICH, 4).await, ["Zürich"]);
    assert_eq!(answers(&bytes, "zurich", ZURICH, 8).await, ["Zürich"]);

    // And a country is still answered from anywhere, which is what tier 0 was always for.
    assert_eq!(answers(&bytes, "suisse", ZURICH, 0).await, ["Suisse"]);
}

#[tokio::test]
async fn zooming_out_widens_the_net_instead_of_emptying_it() {
    // What the tier gate was really buying: a preference for prominent names when the
    // reader is looking at something large. That is the ranking's job, and it does it as a
    // slope -- the proximity scale widens with the zoom until prominence decides -- rather
    // than by refusing to read the shard.
    let bytes = archive(swiss());

    // Both Hauptstrassen are reachable at every zoom, nearest first at a street's scale.
    assert_eq!(answers(&bytes, "hauptstr", ZURICH, 14).await.len(), 2);
    assert_eq!(answers(&bytes, "hauptstr", ZURICH, 4).await.len(), 2);

    // But a query that matches both a city and a street gets the city first once the
    // reader is looking at a country, and the street first when they are looking at a
    // street. Nothing is hidden either way; the order changes.
    let wide = answers(&bytes, "z", ZURICH, 4).await;
    assert_eq!(wide.first().unwrap(), "Zürich");
}

#[tokio::test]
async fn the_reader_is_the_anchor_while_the_reader_is_on_screen() {
    // The rule `Viewport::anchor` states, as the two cases a reader actually has. Lausanne
    // is eighty kilometres from Geneva: far outside a viewport zoomed to Geneva's streets,
    // and comfortably inside one zoomed out to the country.
    let bytes = archive(swiss());
    let from_lausanne = |zoom| Viewport::new(GENEVA, zoom).with_reader(LAUSANNE);

    // Looking at Geneva closely, having gone there on purpose: Geneva's is the one meant.
    assert_eq!(
        seen_from(&bytes, "rue du village", from_lausanne(12))
            .await
            .first()
            .unwrap(),
        "Rue du Village, Genève"
    );

    // Zoomed out far enough to see both, the reader's own is the one meant.
    assert_eq!(
        seen_from(&bytes, "rue du village", from_lausanne(7))
            .await
            .first()
            .unwrap(),
        "Rue du Village, Lausanne"
    );

    // A reader who said nothing about where they are is answered from the map's centre,
    // which is what every request without an `at` gets.
    assert_eq!(
        answers(&bytes, "rue du village", GENEVA, 7).await.first(),
        Some(&"Rue du Village, Genève".to_owned())
    );
}

#[tokio::test]
async fn every_name_finds_one_place_whatever_it_is_called() {
    let bytes = archive(swiss());
    for typed in ["geneve", "Genf", "GINEVRA", "geneva", "genève"] {
        let found = answers(&bytes, typed, LAUSANNE, 10).await;
        assert_eq!(found.first().map(String::as_str), Some("Genève"), "{typed}");
    }
}

#[tokio::test]
async fn a_word_of_the_name_is_enough_and_a_typo_is_forgiven() {
    let bytes = archive(swiss());
    // `gare` is the last word of the name, not the start of it.
    assert_eq!(
        answers(&bytes, "gare", LAUSANNE, 14).await,
        ["Rue de la Gare, Lausanne"]
    );
    // One edit away.
    assert_eq!(
        answers(&bytes, "matterhorm", ZURICH, 12).await,
        ["Matterhorn, Zermatt"]
    );
}

#[tokio::test]
async fn an_answer_carries_what_a_reader_reads_about_it_and_is_not_found_by_it() {
    let mut pizzeria = entry(&["Pizzeria Napoli"], LAUSANNE, Kind::Poi, POI, "Lausanne");
    pizzeria.details = Details {
        category: Some(Category {
            key: "amenity".to_owned(),
            values: vec!["restaurant".to_owned()],
            specialties: vec!["pizza".to_owned()],
        }),
        hours: Some(Hours::Text("nach Vereinbarung".to_owned())),
        identifiers: Identifiers {
            wikidata: Some(42),
            ..Identifiers::default()
        },
        ..Details::default()
    };
    let bytes = archive(vec![pizzeria.clone()]);
    let index = Index::open(bytes).await.expect("an open gazetteer");

    let found = index
        .search(&Query::new("napoli", Viewport::new(LAUSANNE, 14)))
        .await
        .expect("an answer");
    assert_eq!(found[0].details(), &pizzeria.details);

    // A detail is carried, not searched: nothing is called `restaurant`.
    let found = index
        .search(&Query::new("restaurant", Viewport::new(LAUSANNE, 14)))
        .await
        .expect("an answer");
    assert!(found.is_empty());
}

#[tokio::test]
async fn what_is_here_is_the_nearest_point_of_interest_within_reach() {
    let at = |east: f64| [LAUSANNE[0] + east, LAUSANNE[1]];
    let mut cafe = entry(&["Café de Grancy"], at(30.0), Kind::Poi, POI, "Lausanne");
    cafe.details.website = Some("https://grancy.ch".to_owned());
    let bytes = archive(vec![
        // A street right under the click, which is not what was asked for.
        entry(
            &["Avenue du Mont-Blanc"],
            at(0.0),
            Kind::Street,
            STREET,
            "Lausanne",
        ),
        cafe.clone(),
        entry(&["Pizzeria Napoli"], at(-100.0), Kind::Poi, POI, "Lausanne"),
    ]);
    let index = Index::open(bytes).await.expect("an open gazetteer");

    let here = index
        .nearest(at(0.0), 200.0, Kind::Poi)
        .await
        .expect("a read");
    let here = here.expect("a point of interest within reach");
    assert_eq!(here.name(), "Café de Grancy");
    assert_eq!(here.details(), &cafe.details);

    // Nothing that close is an answer, not a failure.
    let nothing = index
        .nearest(at(0.0), 10.0, Kind::Poi)
        .await
        .expect("a read");
    assert!(nothing.is_none());
}

#[tokio::test]
async fn a_feature_the_map_draws_finds_its_own_entry_and_not_its_neighbour() {
    let at = |east: f64| [LAUSANNE[0] + east, LAUSANNE[1]];
    let index = Index::open(archive(vec![
        entry(&["Coop"], at(40.0), Kind::Poi, POI, "Lausanne"),
        entry(&["Café de Grancy"], at(0.0), Kind::Poi, POI, "Lausanne"),
        entry(&["Coop"], at(2_000.0), Kind::Poi, POI, "Lausanne"),
    ]))
    .await
    .expect("an open gazetteer");

    // The Coop drawn here, though the café is nearer the click and another Coop is in town.
    let found = index.named("Coop", at(10.0), 150.0).await.expect("a read");
    let found = found.expect("the Coop drawn here");
    assert!((found.point()[0] - at(40.0)[0]).abs() < 0.1);
    // A name nothing near goes by, and one looked for where it is not.
    assert!(
        index
            .named("Migros", at(0.0), 150.0)
            .await
            .expect("a read")
            .is_none()
    );
    assert!(
        index
            .named("Café de Grancy", at(1_000.0), 150.0)
            .await
            .expect("a read")
            .is_none()
    );
}

#[tokio::test]
async fn what_is_here_is_exact_across_the_edges_of_shards() {
    // The deepest tier crowded enough around Geneva to be cut into many shards, with points
    // of interest scattered over it, so that the nearest one to a click is often across an
    // edge from the shard the click falls in.
    let mut entries = Vec::new();
    for i in 0..60_000 {
        let step = f64::from(i);
        entries.push(entry(
            &["Dorfstrasse"],
            [GENEVA[0] + step * 20.0, GENEVA[1] + (step % 800.0) * 20.0],
            Kind::Street,
            STREET,
            "Nowhere",
        ));
    }
    // A fixed sequence, so a failure reproduces.
    let mut seed: u64 = 7;
    let mut next = move |span: f64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        #[expect(
            clippy::cast_precision_loss,
            reason = "a fraction of the span, not a count"
        )]
        let unit = (seed >> 11) as f64 / (1u64 << 53) as f64;
        unit * span
    };
    let pois: Vec<[f64; 2]> = (0..400)
        .map(|_| [GENEVA[0] + next(1_200_000.0), GENEVA[1] + next(16_000.0)])
        .collect();
    for (i, point) in pois.iter().enumerate() {
        entries.push(entry(
            &[&format!("Shop {i}")],
            *point,
            Kind::Poi,
            POI,
            "Nowhere",
        ));
    }
    let index = Index::open(archive(entries))
        .await
        .expect("an open gazetteer");
    assert!(index.shards() > 4, "the tier should have been cut");

    let radius = 20_000.0;
    for _ in 0..200 {
        let click = [GENEVA[0] + next(1_200_000.0), GENEVA[1] + next(16_000.0)];
        let distance = |p: &[f64; 2]| (p[0] - click[0]).hypot(p[1] - click[1]);
        let expected = pois
            .iter()
            .enumerate()
            .filter(|(_, p)| distance(p) <= radius)
            .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
            .map(|(i, _)| format!("Shop {i}"));
        let here = index
            .nearest(click, radius, Kind::Poi)
            .await
            .expect("a read");
        assert_eq!(
            here.map(|answer| answer.name().to_owned()),
            expected,
            "{click:?}"
        );
    }
}

#[tokio::test]
async fn what_is_around_is_every_entry_of_the_kinds_asked_nearest_first() {
    let at = |east: f64| [LAUSANNE[0] + east, LAUSANNE[1]];
    let index = Index::open(archive(vec![
        entry(
            &["Musée de l'Élysée"],
            at(300.0),
            Kind::Poi,
            POI,
            "Lausanne",
        ),
        entry(
            &["Collège de Béthusy"],
            at(-120.0),
            Kind::Poi,
            POI,
            "Lausanne",
        ),
        entry(
            &["Avenue de Rumine"],
            at(50.0),
            Kind::Street,
            STREET,
            "Lausanne",
        ),
        entry(
            &["Signal de Sauvabelin"],
            at(450.0),
            Kind::Natural,
            14,
            "Lausanne",
        ),
        entry(&["Café de Grancy"], at(900.0), Kind::Poi, POI, "Lausanne"),
    ]))
    .await
    .expect("an open gazetteer");
    let around = |radius: f64, kinds: &[Kind], limit: usize| {
        let index = &index;
        let kinds = kinds.to_vec();
        async move {
            index
                .around(at(0.0), radius, &kinds, limit)
                .await
                .expect("a read")
                .iter()
                .map(|answer| answer.name().to_owned())
                .collect::<Vec<_>>()
        }
    };

    // The street under the point is not what was asked for, and the café is out of reach.
    assert_eq!(
        around(500.0, &[Kind::Poi, Kind::Natural], 10).await,
        [
            "Collège de Béthusy",
            "Musée de l'Élysée",
            "Signal de Sauvabelin"
        ]
    );
    assert_eq!(
        around(500.0, &[Kind::Poi, Kind::Natural], 2).await,
        ["Collège de Béthusy", "Musée de l'Élysée"]
    );
    assert_eq!(
        around(500.0, &[Kind::Street], 10).await,
        ["Avenue de Rumine"]
    );
    // Nothing asked for and nothing there are answers, not failures.
    assert!(around(500.0, &[], 10).await.is_empty());
    assert!(around(500.0, &[Kind::Place], 10).await.is_empty());
    assert!(around(500.0, &[Kind::Poi], 0).await.is_empty());
}

#[tokio::test]
async fn what_is_around_is_exact_across_the_edges_of_shards() {
    // As for what is here: a tier crowded enough to be cut, and points of interest
    // scattered across it, so that a disc meets several shards.
    let mut entries = Vec::new();
    for i in 0..60_000 {
        let step = f64::from(i);
        entries.push(entry(
            &["Dorfstrasse"],
            [GENEVA[0] + step * 20.0, GENEVA[1] + (step % 800.0) * 20.0],
            Kind::Street,
            STREET,
            "Nowhere",
        ));
    }
    let mut seed: u64 = 11;
    let mut next = move |span: f64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        #[expect(
            clippy::cast_precision_loss,
            reason = "a fraction of the span, not a count"
        )]
        let unit = (seed >> 11) as f64 / (1u64 << 53) as f64;
        unit * span
    };
    let pois: Vec<[f64; 2]> = (0..400)
        .map(|_| [GENEVA[0] + next(1_200_000.0), GENEVA[1] + next(16_000.0)])
        .collect();
    for (i, point) in pois.iter().enumerate() {
        entries.push(entry(
            &[&format!("Shop {i}")],
            *point,
            Kind::Poi,
            POI,
            "Nowhere",
        ));
    }
    let index = Index::open(archive(entries))
        .await
        .expect("an open gazetteer");
    assert!(index.shards() > 4, "the tier should have been cut");

    let radius = 30_000.0;
    for _ in 0..100 {
        let centre = [GENEVA[0] + next(1_200_000.0), GENEVA[1] + next(16_000.0)];
        let distance = |p: &[f64; 2]| (p[0] - centre[0]).hypot(p[1] - centre[1]);
        let mut expected: Vec<(usize, &[f64; 2])> = pois
            .iter()
            .enumerate()
            .filter(|(_, p)| distance(p) <= radius)
            .collect();
        expected.sort_by(|a, b| distance(a.1).total_cmp(&distance(b.1)));
        let expected: Vec<String> = expected
            .into_iter()
            .take(5)
            .map(|(i, _)| format!("Shop {i}"))
            .collect();
        let around: Vec<String> = index
            .around(centre, radius, &[Kind::Poi], 5)
            .await
            .expect("a read")
            .iter()
            .map(|answer| answer.name().to_owned())
            .collect();
        assert_eq!(around, expected, "{centre:?}");
    }
}

/// A rectangle from its corners, west-south and east-north.
fn area(min: [f64; 2], max: [f64; 2]) -> Rect {
    Rect::new(min, max)
}

#[tokio::test]
async fn what_is_in_an_area_is_the_most_prominent_first() {
    let at = |east: f64, north: f64| [LAUSANNE[0] + east, LAUSANNE[1] + north];
    let index = Index::open(archive(vec![
        entry(
            &["Café de Grancy"],
            at(100.0, 0.0),
            Kind::Poi,
            16,
            "Lausanne",
        ),
        entry(
            &["Musée de l'Élysée"],
            at(-300.0, 200.0),
            Kind::Poi,
            POI,
            "Lausanne",
        ),
        entry(&["Lausanne"], at(0.0, 0.0), Kind::Place, CITY, "Lausanne"),
        entry(
            &["Avenue de Rumine"],
            at(50.0, 0.0),
            Kind::Street,
            STREET,
            "Lausanne",
        ),
        entry(
            &["Collège de Béthusy"],
            at(400.0, -100.0),
            Kind::Poi,
            POI,
            "Lausanne",
        ),
        // Outside the area, however prominent.
        entry(&["Pully"], PULLY, Kind::Place, 10, "Pully"),
    ]))
    .await
    .expect("an open gazetteer");
    let lausanne = area(at(-1_000.0, -1_000.0), at(1_000.0, 1_000.0));
    let within = |kinds: &[Kind], limit: usize| {
        let index = &index;
        let kinds = kinds.to_vec();
        async move {
            index
                .within(lausanne, &kinds, limit)
                .await
                .expect("a read")
                .iter()
                .map(|answer| answer.name().to_owned())
                .collect::<Vec<_>>()
        }
    };

    // The town, then the museum and the school -- as prominent as each other, so the one
    // nearer the middle first -- and then the café.
    assert_eq!(
        within(&[Kind::Place, Kind::Poi], 10).await,
        [
            "Lausanne",
            "Musée de l'Élysée",
            "Collège de Béthusy",
            "Café de Grancy"
        ]
    );
    assert_eq!(
        within(&[Kind::Place, Kind::Poi], 2).await,
        ["Lausanne", "Musée de l'Élysée"]
    );
    assert_eq!(within(&[Kind::Street], 10).await, ["Avenue de Rumine"]);
    assert!(within(&[], 10).await.is_empty());
    assert!(within(&[Kind::Natural], 10).await.is_empty());
    assert!(within(&[Kind::Poi], 0).await.is_empty());
}

#[tokio::test]
async fn what_is_in_an_area_is_exact_across_the_edges_of_shards() {
    // A deep tier crowded enough to be cut, and points of interest of three prominences
    // scattered across it, so that an area meets several shards and every one of them
    // holds some of the most prominent.
    let mut entries = Vec::new();
    for i in 0..60_000 {
        let step = f64::from(i);
        entries.push(entry(
            &["Dorfstrasse"],
            [GENEVA[0] + step * 20.0, GENEVA[1] + (step % 800.0) * 20.0],
            Kind::Street,
            STREET,
            "Nowhere",
        ));
    }
    let mut seed: u64 = 13;
    let mut next = move |span: f64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        #[expect(
            clippy::cast_precision_loss,
            reason = "a fraction of the span, not a count"
        )]
        let unit = (seed >> 11) as f64 / (1u64 << 53) as f64;
        unit * span
    };
    let pois: Vec<([f64; 2], u8)> = (0..600)
        .map(|i| {
            let point = [GENEVA[0] + next(1_200_000.0), GENEVA[1] + next(16_000.0)];
            (point, [14, 15, 16][i % 3])
        })
        .collect();
    for (i, (point, prominence)) in pois.iter().enumerate() {
        entries.push(entry(
            &[&format!("Shop {i}")],
            *point,
            Kind::Poi,
            *prominence,
            "Nowhere",
        ));
    }
    let index = Index::open(archive(entries))
        .await
        .expect("an open gazetteer");
    assert!(index.shards() > 4, "the tier should have been cut");

    for _ in 0..100 {
        let west = GENEVA[0] + next(1_100_000.0);
        let south = GENEVA[1] + next(8_000.0);
        let asked = area([west, south], [west + 60_000.0, south + 8_000.0]);
        let middle = [west + 30_000.0, south + 4_000.0];
        let from_middle = |p: &[f64; 2]| (p[0] - middle[0]).hypot(p[1] - middle[1]);
        let mut expected: Vec<(usize, &([f64; 2], u8))> = pois
            .iter()
            .enumerate()
            .filter(|(_, (p, _))| asked.contains(Rect::point(*p)))
            .collect();
        expected.sort_by(|a, b| {
            a.1.1
                .cmp(&b.1.1)
                .then(from_middle(&a.1.0).total_cmp(&from_middle(&b.1.0)))
        });
        let expected: Vec<String> = expected
            .into_iter()
            .take(8)
            .map(|(i, _)| format!("Shop {i}"))
            .collect();
        let within: Vec<String> = index
            .within(asked, &[Kind::Poi], 8)
            .await
            .expect("a read")
            .iter()
            .map(|answer| answer.name().to_owned())
            .collect();
        assert_eq!(within, expected, "{asked:?}");
    }
}

#[tokio::test]
async fn a_wide_area_reads_the_wide_tiers_and_stops() {
    use std::sync::atomic::Ordering;

    let index = Index::open(Counting {
        bytes: archive(swiss()),
        reads: std::sync::atomic::AtomicUsize::new(0),
    })
    .await
    .expect("an open gazetteer");
    let opened = index.source().reads.load(Ordering::Relaxed);
    let switzerland = area(
        [GENEVA[0] - 50_000.0, GENEVA[1] - 50_000.0],
        [ZURICH[0] + 50_000.0, ZURICH[1] + 50_000.0],
    );

    // Two cities are enough, and the cities are in the wide tiers: the streets and the
    // pizzerias beneath them are never read.
    let found = index
        .within(switzerland, &[Kind::Place, Kind::Street, Kind::Poi], 2)
        .await
        .expect("a read");
    assert!(
        found.iter().all(|answer| answer.kind() == Kind::Place),
        "{found:?}"
    );
    let wide = index.source().reads.load(Ordering::Relaxed) - opened;

    // Asking for more than the wide tiers hold reads the deep one too. The index keeps
    // the shards it opened, so this costs a read only for a shard the first lookup did not
    // open: a read here is the proof that the first one stopped before the deep tier.
    let all = index
        .within(switzerland, &[Kind::Place, Kind::Street, Kind::Poi], 50)
        .await
        .expect("a read");
    assert!(all.iter().any(|answer| answer.kind() == Kind::Street));
    let deep = index.source().reads.load(Ordering::Relaxed) - opened - wide;
    assert!(
        deep > 0,
        "the deep tier should have been read for more answers"
    );
}

#[tokio::test]
async fn an_empty_query_is_an_empty_answer_and_not_a_failure() {
    let bytes = archive(swiss());
    for typed in ["", "   ", "---", "!?"] {
        assert!(
            answers(&bytes, typed, LAUSANNE, 12).await.is_empty(),
            "{typed:?}"
        );
    }
}

#[tokio::test]
async fn a_name_nothing_is_called_is_an_empty_answer() {
    let bytes = archive(swiss());
    assert!(
        answers(&bytes, "springfield", LAUSANNE, 14)
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_tier_that_outgrows_one_shard_is_cut_and_still_answers() {
    // Enough streets, spread over the country, that the deepest tier cannot be one shard.
    // The archive is then the planet's shape in miniature, which is the point of building
    // the first one this way.
    let mut entries = swiss();
    for i in 0..60_000 {
        let step = f64::from(i);
        entries.push(entry(
            &["Dorfstrasse"],
            [GENEVA[0] + step * 20.0, GENEVA[1] + (step % 800.0) * 20.0],
            Kind::Street,
            STREET,
            "Nowhere",
        ));
    }
    let bytes = archive(entries);

    let index = Index::open(bytes.clone()).await.expect("an open gazetteer");
    assert!(
        index.shards() > 1,
        "the deepest tier should have been cut, got {} shard(s)",
        index.shards()
    );
    assert_eq!(index.entries(), swiss().len() as u64 + 60_000);

    // Cut or not, the archive answers -- and the streets near the reader are the ones it
    // answers with.
    assert_eq!(
        answers(&bytes, "dorfstr", GENEVA, 14).await.len(),
        10,
        "a typeahead shows ten answers, not sixty thousand"
    );
    // And what the other tiers hold is untouched by the cutting.
    assert_eq!(answers(&bytes, "tokyo", GENEVA, 14).await, ["Tokyo"]);
}

#[tokio::test]
async fn bytes_that_are_not_an_archive_are_refused() {
    assert!(
        Index::open(b"not a gazetteer at all".to_vec())
            .await
            .is_err()
    );
}

/// A source that counts what is read through it.
#[derive(Debug)]
struct Counting {
    bytes: Vec<u8>,
    reads: std::sync::atomic::AtomicUsize,
}

impl arpentry_search::ReadAt for Counting {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.bytes.read_at(buffer, offset)
    }

    fn len(&self) -> std::io::Result<u64> {
        arpentry_search::ReadAt::len(&self.bytes)
    }
}

#[tokio::test]
async fn a_typeahead_reads_its_shards_once_and_not_once_a_keystroke() {
    use std::sync::atomic::Ordering;

    let index = Index::open(Counting {
        bytes: archive(swiss()),
        reads: std::sync::atomic::AtomicUsize::new(0),
    })
    .await
    .expect("an open gazetteer");

    let at = Viewport::new(ZURICH, 14);
    let typed = |text: &str| Query::new(text, at);

    // The first keystroke fetches the shards the viewport opens.
    index.search(&typed("h")).await.unwrap();
    let first = index.source().reads.load(Ordering::Relaxed);
    assert!(first > 0, "the first query has to read something");

    // Every keystroke after it is the same viewport, so it is the same shards.
    for text in ["ha", "hau", "haup", "haupt", "hauptstr", "hauptstrasse"] {
        index.search(&typed(text)).await.unwrap();
    }
    assert_eq!(
        index.source().reads.load(Ordering::Relaxed),
        first,
        "a shard already opened should cost no read at all"
    );

    // And the answers are still the answers.
    let found = index.search(&typed("hauptstr")).await.unwrap();
    assert_eq!(found.len(), 2);
}

#[tokio::test]
async fn a_name_and_a_place_find_the_name_around_the_place() {
    // What the reader meant by `dieci lausanne`: the pizzerias called Dieci, around
    // Lausanne. No entry is called both, so a search for every word in one name found
    // nothing -- and from Zürich the shard around Lausanne was never read at all.
    let bytes = archive(swiss());
    for from in [ZURICH, LAUSANNE] {
        let found = answers(&bytes, "dieci lausanne", from, 12).await;
        // The one in the town first, though `Dieci` in Vevey is the better match for the
        // word: the reader said where. Then the next town, then the further ones, which are
        // still answers -- *around Lausanne* is not *only in Lausanne*.
        assert_eq!(
            found[..2],
            ["10' Dieci, Lausanne", "10' Dieci, Pully"],
            "{from:?}"
        );
        for further in ["10' Dieci, Morges", "Dieci, Vevey"] {
            assert!(
                found[2..4].contains(&further.to_owned()),
                "{from:?}: {found:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_place_may_come_first_follow_a_comma_or_be_half_typed() {
    let bytes = archive(swiss());
    for typed in [
        "lausanne dieci",
        "dieci, lausanne",
        "Dieci, Lausanne",
        "dieci laus",
    ] {
        assert_eq!(
            answers(&bytes, typed, ZURICH, 12).await.first().unwrap(),
            "10' Dieci, Lausanne",
            "{typed}"
        );
    }
    // A misspelt place is forgiven as a misspelt name is.
    assert_eq!(
        answers(&bytes, "dieci lausane", ZURICH, 12)
            .await
            .first()
            .unwrap(),
        "10' Dieci, Lausanne"
    );
}

#[tokio::test]
async fn a_name_that_contains_a_place_is_still_a_name() {
    // `route de lausanne` is a street in Geneva, and reading it as `route de` around
    // Lausanne -- where there is a Route de Berne -- must not win over the whole name.
    let bytes = archive(swiss());
    assert_eq!(
        answers(&bytes, "route de lausanne", GENEVA, 14)
            .await
            .first()
            .unwrap(),
        "Route de Lausanne, Genève"
    );
    // And a name that contains one place, followed by another, is found in the second.
    assert_eq!(
        answers(&bytes, "rue de lausanne morges", GENEVA, 14)
            .await
            .first()
            .unwrap(),
        "Rue de Lausanne, Morges"
    );
}

#[tokio::test]
async fn a_place_is_found_from_anywhere_whichever_shard_it_was_cut_into() {
    // Enough streets at the prominence of a main road, around Zürich and around Geneva,
    // that the tier holding towns has to be cut between them. Vevey is then in a shard a
    // reader at Zürich never reads, which is how the planet is everywhere.
    let mut entries = swiss();
    for (i, around) in (0..30_000).map(|i| (i, if i % 2 == 0 { ZURICH } else { GENEVA })) {
        let step = f64::from(i);
        entries.push(entry(
            &["Chemin Communal"],
            [around[0] + (step % 100.0) * 50.0, around[1] + step],
            Kind::Street,
            9,
            "Nowhere",
        ));
    }
    entries.push(entry(&["Veveyweg"], VEVEY, Kind::Street, 9, "Vevey"));
    let bytes = archive(entries);

    // A town is found, because the places are also cut by name.
    assert_eq!(
        answers(&bytes, "vevey", ZURICH, 12).await.first().unwrap(),
        "Vevey, Vevey"
    );
    // And a street by Vevey at a town's prominence, one word no reading can split, is
    // found too, because every word is also written with where it occurs. This was the
    // hole: the shards at Zürich do not hold it, and nothing else was asked.
    assert_eq!(
        answers(&bytes, "veveyweg", ZURICH, 12).await,
        ["Veveyweg, Vevey"]
    );
    // And so is what is around the town.
    assert_eq!(
        answers(&bytes, "dieci vevey", ZURICH, 12)
            .await
            .first()
            .unwrap(),
        "Dieci, Vevey"
    );
}

/// The Swiss gazetteer, with enough streets around Zürich that the deepest tier is cut
/// there: the pizzerias around the lake are then in shards a reader at Zürich never reads,
/// which is how the planet is everywhere.
fn cut_at_zurich() -> Vec<u8> {
    archive(streets_at_zurich())
}

fn streets_at_zurich() -> Vec<Entry> {
    let mut entries = swiss();
    for i in 0..30_000 {
        let step = f64::from(i);
        entries.push(entry(
            &["Dorfstrasse"],
            [ZURICH[0] + (step % 100.0) * 50.0, ZURICH[1] + step],
            Kind::Street,
            STREET,
            "Nowhere",
        ));
    }
    entries
}

#[tokio::test]
async fn a_name_nowhere_near_the_reader_is_answered_with_the_nearest_so_called() {
    // What a reader in Zürich was told for `dieci`: that nothing on the map is called that,
    // though four pizzerias are, around Lausanne. The shards at the reader were the only
    // ones asked -- a cliff at a shard's edge, where the tier gate's was at a zoom.
    let bytes = cut_at_zurich();
    let found = answers(&bytes, "dieci", ZURICH, 12).await;
    // Vevey's is the nearest to Zürich, and the whole of its name.
    assert_eq!(found.first().unwrap(), "Dieci, Vevey", "{found:?}");
    for further in [
        "10' Dieci, Lausanne",
        "10' Dieci, Pully",
        "10' Dieci, Morges",
    ] {
        assert!(found.contains(&further.to_owned()), "{found:?}");
    }

    // Still typing, and a word of the name rather than the start of it.
    assert_eq!(
        answers(&bytes, "10 die", ZURICH, 12).await.len(),
        3,
        "the three called 10' Dieci"
    );

    // A name the reader's shards can answer is answered from them, as before.
    assert_eq!(
        answers(&bytes, "pizzeria", ZURICH, 12)
            .await
            .first()
            .unwrap(),
        "Pizzeria Roma, Zürich"
    );
    // And one nothing is called is still nothing.
    assert!(answers(&bytes, "springfield", ZURICH, 12).await.is_empty());
}

#[tokio::test]
async fn a_name_of_many_words_is_not_hidden_by_nearer_ones_that_share_its_first() {
    // Eighteen words and the one being typed. All around Zürich, in shards nearer than
    // Tokyo's, are names of the sixteen short ones it begins with.
    let short = "aa bb cc dd ee ff gg hh ii jj kk ll mm nn oo pp";
    let mut entries = streets_at_zurich();
    for [east, north] in [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]] {
        let at = [
            ZURICH[0] + east * 2_000_000.0,
            ZURICH[1] + north * 2_000_000.0,
        ];
        let name = format!("{short} musique");
        entries.push(entry(&[&name], at, Kind::Poi, POI, "Near"));
    }
    let name = format!("{short} conservatoire intercommunal musique");
    entries.push(entry(&[&name], TOKYO, Kind::Poi, POI, "Far"));
    let found = answers(&archive(entries), &name, ZURICH, 12).await;
    assert_eq!(found, [format!("{name}, Far")]);
}

#[tokio::test]
async fn a_landmark_is_found_from_afar_though_nearer_shards_hold_its_words() {
    // Around Zürich, in shards nearer than Tokyo's, each word of the tower's name is in a
    // name of its own. Looked for where its words are, the tower is never reached: that is
    // what a reader in Lisbon was told of the Eiffel Tower.
    let mut entries = streets_at_zurich();
    for [east, north] in [[-1.0, 0.0], [1.0, 0.0], [0.0, -1.0], [0.0, 1.0]] {
        let at = [
            ZURICH[0] + east * 2_000_000.0,
            ZURICH[1] + north * 2_000_000.0,
        ];
        for name in ["Skytree Café", "Old Tower", "Tower Skytree-Bar"] {
            entries.push(entry(&[name], at, Kind::Poi, POI, "Near"));
        }
    }
    let tower = |names: &[&str], prominence| entry(names, TOKYO, Kind::Poi, prominence, "墨田区");
    entries.push(tower(&["東京スカイツリー", "Skytree Tower"], POI));
    let known = tower(
        &["東京スカイツリー", "Skytree Tower", "Torre di Tokyo"],
        CITY,
    );

    let unknown = archive(entries.clone());
    let bytes = archive_with(entries, vec![known]);
    let tokyo = "東京スカイツリー, 墨田区".to_owned();
    for typed in ["skytree tower", "skytree tow", "torre di tokyo"] {
        let before = answers(&unknown, typed, ZURICH, 12).await;
        assert_ne!(before.first(), Some(&tokyo), "{typed}: {before:?}");
        let found = answers(&bytes, typed, ZURICH, 12).await;
        assert_eq!(found.first(), Some(&tokyo), "{typed}: {found:?}");
        let times = found.iter().filter(|name| **name == tokyo).count();
        assert_eq!(times, 1, "one thing, though it is written twice");
    }
}

#[tokio::test]
async fn a_landmark_answers_to_its_name_and_not_to_a_word_of_it() {
    // The Universal Postal Union goes by a name in every language, and is not what a reader
    // after the post office down the road means by one word of them.
    let post = entry(&["Poststelle"], ZURICH, Kind::Poi, POI, "Zürich");
    let union =
        |names: &[&str], prominence| entry(names, LAUSANNE, Kind::Poi, prominence, "Lausanne");
    let mut entries = swiss();
    entries.extend([post, union(&["Weltverein"], POI)]);
    let known = union(&["Weltverein", "Postal Union", "Unione postale"], CITY);
    let bytes = archive_with(entries, vec![known]);
    for typed in ["post", "posta", "postel", "union"] {
        let found = answers(&bytes, typed, ZURICH, 12).await;
        let meant = found.contains(&"Weltverein, Lausanne".to_owned());
        assert!(!meant, "{typed}: {found:?}");
    }
    let found = answers(&bytes, "postal un", ZURICH, 12).await;
    assert_eq!(found.first().unwrap(), "Weltverein, Lausanne");
}

#[tokio::test]
async fn an_archive_written_again_with_landmarks_is_the_one_built_with_them() {
    let directory = tempfile::tempdir().expect("a temporary directory");
    let at = |name: &str| directory.path().join(name);
    // Enough streets that the shards cut in space are several, and a place with two names.
    let mut entries = swiss();
    entries.extend(streets_at_zurich());
    let union =
        |names: &[&str], prominence| entry(names, LAUSANNE, Kind::Poi, prominence, "Lausanne");
    entries.push(union(&["Weltverein"], POI));
    let known = |name: &str| vec![union(&["Weltverein", name], CITY)];

    build(entries.clone(), known("Postal Union"), &at("built")).expect("a gazetteer");
    build(entries.clone(), known("Old Name"), &at("before")).expect("a gazetteer");
    let read = arpentry_search::entries(&at("before")).expect("an archive");
    // What it was built from, and not the landmark it was given.
    let said = |entry: &Entry| {
        (
            entry.names.clone(),
            entry.prominence,
            entry.locality.clone(),
        )
    };
    let mut read: Vec<_> = read.map(|entry| said(&entry.expect("an entry"))).collect();
    let mut given: Vec<_> = entries.iter().map(said).collect();
    read.sort();
    given.sort();
    assert!(read == given, "{} entries of {}", read.len(), given.len());
    let summary = rebuild(&at("before"), known("Postal Union"), &at("after")).expect("rewritten");
    assert_eq!(summary.entries, entries.len() as u64);

    let bytes = |name| std::fs::read(at(name)).expect("the gazetteer's bytes");
    let (built, after) = (bytes("built"), bytes("after"));
    for typed in [
        "postal union",
        "old name",
        "lausanne",
        "genf",
        "dieci lausanne",
        "hauptstr",
        "dorfstrasse",
        "vevey",
        "weltverein",
        "dieci",
    ] {
        for from in [ZURICH, TOKYO, LAUSANNE] {
            assert_eq!(
                answers(&after, typed, from, 12).await,
                answers(&built, typed, from, 12).await,
                "{typed}"
            );
        }
    }
    let found = answers(&after, "postal union", TOKYO, 12).await;
    assert_eq!(
        found
            .iter()
            .filter(|name| **name == "Weltverein, Lausanne")
            .count(),
        1
    );
}

#[tokio::test]
async fn looking_further_costs_reads_only_while_the_reader_is_short_of_answers() {
    use std::sync::atomic::Ordering;

    let index = Index::open(Counting {
        bytes: cut_at_zurich(),
        reads: std::sync::atomic::AtomicUsize::new(0),
    })
    .await
    .expect("an open gazetteer");
    let reads = || index.source().reads.load(Ordering::Relaxed);
    let typed = |text: &str| Query::new(text, Viewport::new(ZURICH, 12));

    // Ten Dorfstrassen at the reader fill the answer, and nothing further is read.
    index.search(&typed("dorfstrasse")).await.unwrap();
    let local = reads();
    index.search(&typed("dorfstrasse")).await.unwrap();
    assert_eq!(reads(), local);

    // A name nowhere near costs the words shard and the shards where it is, once.
    let found = index.search(&typed("dieci")).await.unwrap();
    assert!(!found.is_empty());
    let far = reads();
    assert!(
        far > local,
        "the pizzerias are in shards Zürich's reader does not read"
    );
    index.search(&typed("dieci")).await.unwrap();
    assert_eq!(
        reads(),
        far,
        "and a shard already opened costs no read at all"
    );
}

#[tokio::test]
async fn a_place_is_found_once_though_it_is_written_twice() {
    // In space and by name: the answer names it once. The streets named after it are other
    // entries, and stay.
    let bytes = archive(swiss());
    let found = answers(&bytes, "lausanne", LAUSANNE, 12).await;
    assert_eq!(found.first().unwrap(), "Lausanne");
    assert_eq!(found.iter().filter(|name| *name == "Lausanne").count(), 1);
}

#[tokio::test]
async fn typing_a_place_reads_around_it_once_and_not_once_a_keystroke() {
    use std::sync::atomic::Ordering;

    let index = Index::open(Counting {
        bytes: archive(swiss()),
        reads: std::sync::atomic::AtomicUsize::new(0),
    })
    .await
    .expect("an open gazetteer");
    let typed = |text: &str| Query::new(text, Viewport::new(ZURICH, 12));

    // Up to the third letter of the place, whatever it costs.
    for text in ["d", "di", "dieci", "dieci l", "dieci la", "dieci lau"] {
        index.search(&typed(text)).await.unwrap();
    }
    let settled = index.source().reads.load(Ordering::Relaxed);

    // Past it, the place is Lausanne on every keystroke, so its shards are the same ones.
    for text in ["dieci laus", "dieci lausa", "dieci lausanne"] {
        index.search(&typed(text)).await.unwrap();
    }
    assert_eq!(index.source().reads.load(Ordering::Relaxed), settled);
}

#[tokio::test]
async fn an_archive_with_a_byte_wrong_or_its_end_missing_is_answered_or_refused() {
    let whole = archive(swiss());
    // The header, and the directories it points at: the shards between them are compressed
    // with a checksum of their own.
    let directories = u64::from_le_bytes(whole[8..16].try_into().unwrap());
    let directories = usize::try_from(directories).unwrap();
    let header = 0..48;
    for at in header.chain(directories..whole.len()) {
        for flip in [0x01, 0x80, 0xff] {
            let mut bytes = whole.clone();
            bytes[at] ^= flip;
            let Ok(index) = Index::open(bytes).await else {
                continue;
            };
            let zoom = Viewport::new(LAUSANNE, 12);
            for typed in ["dieci lausanne", "hauptstr", "tokyo"] {
                let _ = index.search(&Query::new(typed, zoom)).await;
            }
            let _ = index.nearest(LAUSANNE, 5_000.0, Kind::Place).await;
        }
        let end_missing = whole[..at].to_vec();
        assert!(Index::open(end_missing).await.is_err(), "{at}");
    }
}
