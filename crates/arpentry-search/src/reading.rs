//! Reading a query as *what* the reader wants and *where* they want it.
//!
//! `dieci lausanne` is not a name. It is a name and a place: the pizzerias called Dieci,
//! around Lausanne. Nothing is called both, so a search that asks for every word in one
//! name answers it with nothing.
//!
//! The geocoders that answer this well agree on the shape. Nominatim assigns each word of
//! a query to the name or to the address and ranks the assignments against each other;
//! Carmen matches a phrase among the places and another among the points of interest, and
//! counts the two together only where they overlap. Either way the query is *read* before
//! it is searched, more than one way, and the readings compete in the ranking rather than
//! one of them being chosen up front -- because `route de lausanne` is a street in Geneva
//! and not *route de* near Lausanne, and only the answers can say which a reader meant.
//!
//! So a query here is read as the whole of it being a name, which is what it always was,
//! and as a name followed or preceded by a place. What the readings find is the index's
//! business; this module only enumerates them.

use crate::normalize::{normalize, tokens};
use crate::shard::Asked;

/// The most words a place is named with: `La Chaux-de-Fonds` is four.
const WHERE_WORDS: usize = 4;

/// The fewest letters a place still being typed is looked up with.
///
/// Below it, `dieci l` would re-anchor the query on whichever town begins with *l* and ranks
/// best, then on another at `dieci la`, each costing a shard read nobody wanted; at three
/// letters the prefix has usually settled on the town the reader is typing.
const SHORTEST_PLACE: usize = 3;

/// One way of reading a query.
#[derive(Debug, Clone)]
pub(crate) struct Reading {
    /// What the reader is looking for, asked of the names.
    pub(crate) what: Asked,
    /// Where they are looking for it, asked of the places; `None` when the whole query is
    /// the name.
    pub(crate) place: Option<Asked>,
}

/// Every way the text can be read, the whole of it as a name first. Empty when nothing a
/// name could be keyed by was typed.
///
/// A comma settles the question: `dieci, lausanne` is read only as a name and a place, and
/// a third phrase -- `dieci, lausanne, vaud` -- is not yet read at all. Without one, a run of
/// up to [`WHERE_WORDS`] at the end or at the start may be the place, and the rest, never
/// empty, the name.
pub(crate) fn readings(text: &str) -> Vec<Reading> {
    // A comma is erased by `normalize`, so the phrases are cut before it runs.
    let phrases: Vec<String> = text
        .split(',')
        .map(normalize)
        .filter(|phrase| !phrase.is_empty())
        .collect();
    match phrases.as_slice() {
        [] => Vec::new(),
        [whole] => split(whole),
        [what, place, rest @ ..] => {
            let place: Vec<&str> = tokens(place).collect();
            // The place is still being typed only when it is the last phrase.
            let place = (!rest.is_empty() || typed_enough(&place))
                .then(|| Asked::words(&place))
                .flatten();
            let what: Vec<&str> = tokens(what).collect();
            Asked::words(&what)
                .map(|what| Reading { what, place })
                .into_iter()
                .collect()
        }
    }
}

/// The readings of one phrase: whole, then each run at either end as the place.
fn split(phrase: &str) -> Vec<Reading> {
    let words: Vec<&str> = tokens(phrase).collect();
    let Some(whole) = Asked::words(&words) else {
        return Vec::new();
    };
    let mut readings = vec![Reading {
        what: whole,
        place: None,
    }];
    let mut read = |what: &[&str], place: &[&str]| {
        if let (Some(what), Some(place)) = (Asked::words(what), Asked::words(place)) {
            readings.push(Reading {
                what,
                place: Some(place),
            });
        }
    };
    for size in 1..=WHERE_WORDS.min(words.len() - 1) {
        // `dieci lausanne`: the place ends the query, so its last word is still being typed.
        let (what, place) = words.split_at(words.len() - size);
        if typed_enough(place) {
            read(what, place);
        }
        // `lausanne dieci`: the place was typed out before the name began.
        let (place, what) = words.split_at(size);
        read(what, place);
    }
    readings
}

/// Whether a place whose last word is still being typed has enough of it to look up.
fn typed_enough(place: &[&str]) -> bool {
    place
        .last()
        .is_some_and(|last| last.chars().count() >= SHORTEST_PLACE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The readings as `what | where` strings, so a test states them the way a reader
    /// would.
    fn read(text: &str) -> Vec<String> {
        readings(text)
            .iter()
            .map(|reading| match &reading.place {
                Some(place) => format!("{} | {}", reading.what.key, place.key),
                None => reading.what.key.clone(),
            })
            .collect()
    }

    #[test]
    fn one_word_is_only_a_name() {
        assert_eq!(read("Lausanne"), ["lausanne"]);
    }

    #[test]
    fn a_place_may_follow_the_name_or_lead_it() {
        assert_eq!(
            read("dieci lausanne"),
            ["dieci lausanne", "dieci | lausanne", "lausanne | dieci"]
        );
        assert_eq!(
            read("rue de lausanne morges"),
            [
                "rue de lausanne morges",
                "rue de lausanne | morges",
                "de lausanne morges | rue",
                "rue de | lausanne morges",
                "lausanne morges | rue de",
                "rue | de lausanne morges",
                "morges | rue de lausanne",
            ]
        );
    }

    #[test]
    fn a_place_is_at_most_four_words() {
        let readings = read("aa bb cc dd ee ff ggg");
        // The whole, then four sizes at two ends.
        assert_eq!(readings.len(), 1 + 4 * 2);
        assert!(readings.contains(&"aa bb cc | dd ee ff ggg".to_owned()));
        assert!(!readings.contains(&"aa bb | cc dd ee ff ggg".to_owned()));
    }

    #[test]
    fn a_place_still_being_typed_waits_for_three_letters() {
        assert_eq!(read("dieci l"), ["dieci l", "l | dieci"]);
        assert_eq!(read("dieci la"), ["dieci la", "la | dieci"]);
        assert_eq!(
            read("dieci lau"),
            ["dieci lau", "dieci | lau", "lau | dieci"]
        );
    }

    #[test]
    fn a_comma_settles_which_is_the_place() {
        assert_eq!(read("dieci, lausanne"), ["dieci | lausanne"]);
        assert_eq!(
            read("Rue de Lausanne, Morges"),
            ["rue de lausanne | morges"]
        );
        // Still typing the place after the comma: the name alone, until it is long enough.
        assert_eq!(read("dieci, l"), ["dieci"]);
        // A phrase after the place is not read yet, and the place is typed out.
        assert_eq!(read("dieci, la, vaud"), ["dieci | la"]);
        // A comma with nothing after it is no place at all.
        assert_eq!(read("dieci,"), ["dieci"]);
    }

    #[test]
    fn nothing_typed_is_no_reading() {
        assert!(readings("").is_empty());
        assert!(readings(" , ,").is_empty());
    }
}
