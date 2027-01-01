//! The landmarks: the things on Earth that many wikis write about, with where they are.
//!
//! A map's data says what a castle is and not that the world knows it: a tower in Paris and
//! a village museum carry the same tags. How many wikis have a page about a thing is the
//! measure of that which the Wikidata dump already holds.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;

use memchr::memmem::{Finder, FinderRev};
use serde::Deserialize;

use crate::dump::{self, EVERY_LANGUAGE, Statement, Term, best, object};
use crate::error::Result;
use crate::item::Localized;

/// Something the world writes about, at a point.
#[derive(Debug, Clone, PartialEq)]
pub struct Landmark {
    /// The number of its Wikidata item.
    pub item: u64,
    /// Where it is, in degrees: longitude, then latitude.
    pub point: [f64; 2],
    /// How many wikis have a page about it, in any language.
    pub sitelinks: usize,
    /// What it is called, in every language Wikidata names it in, in the order of their
    /// codes.
    pub names: Vec<Localized>,
}

/// Hands `visit` every item of a Wikidata dump, `latest-all.json`, that at least `sitelinks`
/// wikis write about, that says where on Earth it is, and that says no population.
///
/// A thing with a population is a town or a region, which a map's own data ranks by it. What
/// is left is not all to be seen -- a battle has a place too -- and is for the caller to
/// look for on the map.
///
/// One pass over the dump, in its order, each item once however often the dump has it.
/// Returns how many landmarks there were.
///
/// # Errors
///
/// When the dump cannot be read. A line that is not an item as the dump writes one is
/// skipped.
pub fn landmarks(
    dump: impl BufRead,
    sitelinks: usize,
    mut visit: impl FnMut(Landmark),
) -> Result<usize> {
    let located = Located::new(sitelinks);
    let mut seen = HashSet::new();
    dump::lines(dump, |line| {
        if !located.may(line) {
            return;
        }
        if let Some(landmark) = landmark(line)
            && landmark.sitelinks >= sitelinks
            && seen.insert(landmark.item)
        {
            visit(landmark);
        }
    })?;
    Ok(seen.len())
}

/// Whether a line may hold a landmark, from its bytes alone, which saves parsing the ninety
/// nine in a hundred that do not. It may say yes to one that does not, and never no to one
/// that does.
struct Located {
    at_least: usize,
    coordinates: Finder<'static>,
    sitelinks: FinderRev<'static>,
    sitelink: Finder<'static>,
}

impl Located {
    fn new(at_least: usize) -> Self {
        Self {
            at_least,
            coordinates: Finder::new(br#""P625":"#),
            sitelinks: FinderRev::new(br#""sitelinks":"#),
            sitelink: Finder::new(br#""site":"#),
        }
    }

    fn may(&self, line: &[u8]) -> bool {
        // The sitelinks are the last object of a line but its revision, and the shorter.
        let Some(at) = self.sitelinks.rfind(line) else {
            return false;
        };
        self.sitelink
            .find_iter(&line[at..])
            .take(self.at_least)
            .count()
            == self.at_least
            && self.coordinates.find(&line[..at]).is_some()
    }
}

/// The landmark a line holds, or `None` for an item that is not one: it says no place, or
/// one that is not on Earth, or a population.
fn landmark(line: &[u8]) -> Option<Landmark> {
    let item = dump::item_number(line)?;
    let entity: Entity = serde_json::from_slice(line).ok()?;
    if best(&entity.claims.population).next().is_some() {
        return None;
    }
    let point = best(&entity.claims.coordinates).find_map(|statement| {
        let value = statement.value()?;
        // The craters of the Moon have coordinates too.
        let globe = value.get("globe")?.as_str()?;
        let degrees = |key| value.get(key)?.as_f64();
        globe
            .ends_with("/Q2")
            .then(|| Some([degrees("longitude")?, degrees("latitude")?]))?
    })?;
    let mut names: Vec<Localized> = entity
        .labels
        .into_iter()
        .map(|(language, label)| Localized {
            language,
            text: label.value,
        })
        .collect();
    names.sort_by(|a, b| {
        // The name that is the same in every language first: it stands for all of them.
        let rank = |name: &Localized| name.language != EVERY_LANGUAGE;
        (rank(a), &a.language).cmp(&(rank(b), &b.language))
    });
    Some(Landmark {
        item,
        point,
        sitelinks: entity.sitelinks.len(),
        names,
    })
}

/// The parts of a Wikidata line a landmark is made of.
#[derive(Deserialize)]
struct Entity {
    #[serde(default, deserialize_with = "object")]
    labels: HashMap<String, Term>,
    #[serde(default, deserialize_with = "object")]
    sitelinks: HashMap<String, serde_json::Value>,
    #[serde(default, deserialize_with = "object")]
    claims: Claims,
}

#[derive(Default, Deserialize)]
struct Claims {
    #[serde(rename = "P625", default)]
    coordinates: Vec<Statement>,
    #[serde(rename = "P1082", default)]
    population: Vec<Statement>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An item at a point of a globe, that this many wikis write about.
    fn line(item: u64, globe: &str, claims: &str, wikis: usize) -> String {
        let sitelinks: Vec<String> = (0..wikis)
            .map(|wiki| format!(r#""w{wiki}wiki":{{"site":"w{wiki}wiki","title":"x"}}"#))
            .collect();
        format!(
            concat!(
                r#"{{"type":"item","id":"Q{}","labels":{{"fr":{{"value":"Tour"}},"#,
                r#""en":{{"value":"Tower"}},"mul":{{"value":"T"}}}},"claims":{{"P625":[{{"mainsnak":"#,
                r#"{{"datavalue":{{"value":{{"latitude":48.5,"longitude":2.25,"globe":"#,
                r#""http://www.wikidata.org/entity/{}"}}}}}},"rank":"normal"}}]{}}},"sitelinks":{{{}}}}},"#
            ),
            item,
            globe,
            claims,
            sitelinks.join(",")
        )
    }

    fn found(dump: &str, sitelinks: usize) -> Vec<Landmark> {
        let mut found = Vec::new();
        let count = landmarks(dump.as_bytes(), sitelinks, |landmark| found.push(landmark)).unwrap();
        assert_eq!(count, found.len());
        found
    }

    #[test]
    fn a_landmark_is_what_enough_wikis_write_about() {
        let dump = format!("[\n{}\n{}\n]\n", line(1, "Q2", "", 3), line(2, "Q2", "", 2));
        let found = found(&dump, 3);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].item, 1);
        assert_eq!(found[0].sitelinks, 3);
        assert_eq!(found[0].point, [2.25, 48.5]);
        let names: Vec<_> = found[0].names.iter().map(|name| &*name.text).collect();
        assert_eq!(names, ["T", "Tower", "Tour"]);
    }

    #[test]
    fn an_item_the_dump_repeats_is_one_landmark() {
        let dump = [line(1, "Q2", "", 3), line(1, "Q2", "", 3)].join("\n");
        assert_eq!(found(&dump, 3).len(), 1);
    }

    #[test]
    fn a_town_and_a_crater_of_the_moon_are_no_landmarks() {
        let population =
            r#","P1082":[{"mainsnak":{"datavalue":{"value":{"amount":"+9"}}},"rank":"normal"}]"#;
        let dump = [line(1, "Q2", population, 3), line(2, "Q405", "", 3)].join("\n");
        assert!(found(&dump, 1).is_empty());
    }

    #[test]
    fn an_item_that_says_no_place_is_no_landmark() {
        let dump = r#"{"type":"item","id":"Q1","labels":[],"claims":[],"sitelinks":{"enwiki":{"site":"enwiki","title":"P625"}}}"#;
        assert!(found(dump, 1).is_empty());
        assert!(found("not an item\n", 0).is_empty());
    }
}
