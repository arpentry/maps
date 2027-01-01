//! The query set: a fixed list of queries with the answer each should give.
//!
//! `docs/search.md` §6 is blunt about this being the cheapest thing here to get wrong --
//! nobody can judge a ranking by looking at a few results and nodding -- and §7 puts it
//! before the index so that we judge the index rather than admire it. So it is a program
//! rather than a paragraph, and it is run against a real archive:
//!
//! ```sh
//! arpentry-basemap index data/places data/switzerland.gazetteer
//! cargo run --release -p arpentry-gazetteer --example queryset -- data/switzerland.gazetteer
//! ```
//!
//! An expectation is the name the first answer should carry, or `name, locality` where the
//! name alone does not say which one was meant. Where one fails, the weights
//! of [`arpentry_search::Weights`] are what to reach for first, and they tune without
//! rebuilding the archive.

use arpentry_collection::mercator;
use arpentry_search::{Index, Query, Viewport};

/// Where a reader is, in degrees, as a page would send it.
const LAUSANNE: (f64, f64) = (6.633, 46.519);
const GENEVA: (f64, f64) = (6.143, 46.204);
const ZURICH: (f64, f64) = (8.541, 47.376);
const ZERMATT: (f64, f64) = (7.748, 46.021);

/// What is asked, from where, at what zoom, and the name the first answer should carry.
const QUERIES: &[(&str, (f64, f64), u8, &str)] = &[
    // Language: one place, four spellings, and the answer renders the official one.
    ("geneve", LAUSANNE, 12, "Genève"),
    ("genf", LAUSANNE, 12, "Genève"),
    ("geneva", LAUSANNE, 12, "Genève"),
    ("genève", LAUSANNE, 12, "Genève"),
    // Still typing.
    ("gen", LAUSANNE, 12, "Genève"),
    ("zur", ZURICH, 12, "Zürich"),
    // Ambiguity: the one near the reader wins, and the locality tells them apart.
    ("hauptstrasse", ZURICH, 14, "Hauptstrasse"),
    ("rue du rhone", GENEVA, 14, "Rue du Rhône"),
    ("bahnhofstrasse", ZURICH, 14, "Bahnhofstrasse"),
    ("dorfstrasse", ZURICH, 14, "Dorfstrasse"),
    // A word of the name rather than the start of it.
    ("gare", LAUSANNE, 14, "Gare de Lausanne"),
    // Natural features.
    ("matterhorn", ZERMATT, 12, "Matterhorn"),
    ("cervin", ZERMATT, 12, "Matterhorn"),
    ("lac leman", GENEVA, 10, "Le Léman"),
    // A typo, one edit out.
    ("matterhorm", ZERMATT, 12, "Matterhorn"),
    ("lausane", LAUSANNE, 12, "Lausanne"),
    // A prominent place outside the viewport: findable from across the country.
    ("lausanne", ZURICH, 10, "Lausanne"),
    ("bern", GENEVA, 10, "Bern"),
    // The spelling that is not a marked letter.
    ("zurich", ZURICH, 12, "Zürich"),
    // A name and a place. Four pizzerias share the name around the lake, and only their
    // municipality says which town each is in.
    ("dieci lausanne", ZURICH, 12, "10' dieci, Lausanne"),
    ("dieci lausanne", LAUSANNE, 12, "10' dieci, Lausanne"),
    ("lausanne dieci", ZURICH, 12, "10' dieci, Lausanne"),
    ("dieci, lausanne", ZURICH, 12, "10' dieci, Lausanne"),
    ("dieci laus", ZURICH, 12, "10' dieci, Lausanne"),
    ("dieci vevey", LAUSANNE, 12, "Dieci, Vevey"),
    ("dieci pully", ZURICH, 12, "10' dieci, Pully"),
    (
        "bahnhofstrasse wadenswil",
        LAUSANNE,
        12,
        "Bahnhofstrasse, Wädenswil",
    ),
    (
        "rue de lausanne morges",
        GENEVA,
        14,
        "Rue de Lausanne, Morges",
    ),
    // A name that holds a place is still a name.
    ("route de lausanne", GENEVA, 14, "Route de Lausanne, Genève"),
    ("gare lausanne", ZURICH, 12, "Gare de Lausanne"),
    // A town is found from across the country, whichever shard it was cut into.
    ("vevey", ZURICH, 10, "Vevey"),
    ("pully", ZURICH, 10, "Pully"),
    // A name looked for beyond the reader's shards, because they hold too few. They hold it
    // only as a word of a name, and a shard eighty kilometres off holds it whole; the first
    // answer should be the one in town. Fails at the default weights, where being the
    // whole name is worth more than any distance -- which no query showed until a name was
    // looked for beyond the reader's shards.
    ("dieci", GENEVA, 12, "10' dieci, Genève"),
];

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: queryset <archive>")?;
    let index = Index::open(std::fs::read(&path)?).await?;
    eprintln!(
        "{path}: {} entries in {} shards\n",
        index.entries(),
        index.shards()
    );

    let mut failed = 0;
    for (text, (lon, lat), zoom, expected) in QUERIES {
        let viewport = Viewport::new(mercator::from_degrees(*lon, *lat), *zoom);
        let answers = index
            .search(&Query::new(*text, viewport).with_limit(3))
            .await?;

        let first = answers.first();
        let ok = first.is_some_and(|answer| match expected.split_once(", ") {
            Some((name, locality)) => answer.name() == name && answer.locality() == Some(locality),
            None => answer.name() == *expected,
        });
        if !ok {
            failed += 1;
        }
        println!(
            "{} {text:<16} z{zoom:<3} want {expected}",
            if ok { "ok  " } else { "FAIL" }
        );
        for answer in &answers {
            println!(
                "        {:<34} {:<18} {:<14} {:.2}",
                answer.name(),
                answer.locality().unwrap_or("-"),
                format!("{:?}", answer.kind()).to_lowercase(),
                answer.score()
            );
        }
        if answers.is_empty() {
            println!("        (nothing)");
        }
    }

    println!(
        "\n{} of {} answered as expected",
        QUERIES.len() - failed,
        QUERIES.len()
    );
    Ok(())
}
