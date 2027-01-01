//! What a named feature is, and how much its name matters.
//!
//! Two judgements, made once at build time because the query cannot afford them. Both are
//! the kind of thing a query set argues with -- `docs/search.md` §6 is clear that nobody can
//! judge a ranking by looking at a few results and nodding -- so they are written to be
//! read and edited, as tables rather than as cleverness.

use arpentry_collection::{FeatureRef, ValueRef};
use arpentry_search::Kind;

/// The tag keys that name a feature, beyond `name:*` which is matched by its prefix.
///
/// A gazetteer wants every spelling a reader might type, so the local, old and short forms
/// key the entry as the official one does. `name:*` carries the languages, which is what
/// makes `Genf` find Genève.
const NAME_KEYS: [&str; 5] = ["name", "alt_name", "loc_name", "old_name", "short_name"];

/// The `name:*` qualifiers that do not name the feature.
///
/// The language space is open-ended -- `name:gsw-CH-ZH`, `name:zh-Latn-pinyin` and
/// `name:Mundart` are all real, so no pattern admits the languages without excluding some of
/// them -- but the qualifiers that mean something other than a name are a short, known list.
/// So this is a denial rather than an admission.
///
/// `etymology` is the one that matters: it names who a street was named *after*, and
/// indexing it would answer `Napoleon` with every street in Geneva named for him. `left` and
/// `right` name the areas on either side of a boundary, which are not the boundary.
/// `prefix`, `pronunciation`, `source`, `wikidata` and the rest are notes about the name
/// rather than the name.
const NOT_NAMES: [&str; 16] = [
    "etymology",
    "prefix",
    "prefix_short",
    "suffix",
    "language",
    "source",
    "note",
    "signed",
    "pronunciation",
    "wikidata",
    "wikipedia",
    "start_date",
    "end_date",
    "left",
    "right",
    "description",
];

/// Whether a tag key is one that names the feature.
pub(crate) fn is_name(key: &str) -> bool {
    if NAME_KEYS.contains(&key) {
        return true;
    }
    let Some(qualifier) = key.strip_prefix("name:") else {
        return false;
    };
    // The first segment decides, so `name:etymology:wikidata` goes with `name:etymology`.
    let head = qualifier.split(':').next().unwrap_or_default();
    !head.is_empty() && !NOT_NAMES.contains(&head)
}

/// Every name a feature is known by, the canonical one first, without repeats.
///
/// `name` leads because it is what the answer renders; the rest key the entry and are kept
/// so that choosing a language later needs no rebuild.
pub(crate) fn names(feature: &FeatureRef<'_>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut push = |value: ValueRef<'_>| {
        if let Some(name) = value.as_str() {
            let name = name.trim();
            // A name of one character is a label, not something anyone searches for, and
            // OpenStreetMap carries a few `name=?`.
            if name.len() > 1 && !names.iter().any(|kept| kept == name) {
                names.push(name.to_owned());
            }
        }
    };
    if let Some(name) = feature.get("name") {
        push(name);
    }
    for (key, value) in feature.tags() {
        if key != "name" && is_name(key) {
            push(value);
        }
    }
    names
}

/// The keys that make a feature a point of interest.
const POI: [&str; 11] = [
    "amenity",
    "shop",
    "tourism",
    "office",
    "historic",
    "leisure",
    "emergency",
    "railway",
    "aeroway",
    "public_transport",
    "craft",
];

/// The `place` values that name a region rather than a settlement.
const REGIONS: [&str; 6] = ["state", "region", "province", "county", "district", "sea"];

/// What a stranger navigates by: the stations, however they are tagged. A main station is
/// one of the few points of interest that belongs near the top of an answer, and
/// OpenStreetMap spells it several ways.
fn is_station(feature: &FeatureRef<'_>) -> bool {
    let is = |key: &str, values: &[&str]| {
        feature
            .get(key)
            .and_then(|value| value.as_str())
            .is_some_and(|value| values.contains(&value))
    };
    is("railway", &["station", "halt"])
        || is("public_transport", &["station"])
        || is("amenity", &["bus_station", "ferry_terminal"])
        || is("building", &["train_station"])
        || is("aeroway", &["aerodrome", "terminal"])
}

/// The furniture of a road: these carry `highway` and are not streets.
const FURNITURE: [&str; 8] = [
    "bus_stop",
    "crossing",
    "traffic_signals",
    "street_lamp",
    "turning_circle",
    "stop",
    "give_way",
    "milestone",
];

/// What a feature is, or `None` when it is not something a reader looks for by name.
///
/// The order is the order of specificity: a village that also carries a `tourism` tag is a
/// place, not a point of interest.
///
/// **An address is excluded by construction, not by a rule of its own.** A classification
/// needs a tag saying what the thing is, and `addr:housenumber` says only where it is, so a
/// house number falls through to `None` on its own. That matters because there are two
/// orders of magnitude more addresses than everything else. A building that carries a name
/// and says it is a building is kept for the name, which is the behaviour wanted. A source
/// that publishes its addresses as points has them made entries apart, in
/// [`ADDRESSES`](crate::ADDRESSES), past every street.
pub(crate) fn kind(feature: &FeatureRef<'_>) -> Option<Kind> {
    let has = |key: &str| feature.has(key);
    let is = |key: &str, values: &[&str]| {
        feature
            .get(key)
            .and_then(|value| value.as_str())
            .is_some_and(|value| values.contains(&value))
    };

    if has("place") {
        // A canton, a region or a county is a region, not a settlement, however it is
        // tagged: `place=state` on the canton of Bern would otherwise make it a place
        // called Bern more prominent than the city of that name inside it.
        return Some(if is("place", &REGIONS) {
            Kind::Administrative
        } else {
            Kind::Place
        });
    }
    if is("boundary", &["administrative"]) {
        return Some(Kind::Administrative);
    }
    if has("highway") {
        return Some(if is("highway", &FURNITURE) {
            Kind::Poi
        } else {
            Kind::Street
        });
    }
    if has("natural") || has("waterway") || has("glacier:type") || has("mountain_pass") {
        return Some(Kind::Natural);
    }
    if POI.iter().any(|key| has(key)) || has(crate::LISTED) {
        return Some(Kind::Poi);
    }
    if has("building") || has("landuse") || has("man_made") || has("bridge") || has("tunnel") {
        return Some(Kind::Other);
    }
    None
}

/// The zoom a map would first write this name at, which is what prominence means.
///
/// It is the same judgement `arpentry-basemap`'s ladder makes for the labels it draws, over
/// a wider set of features: that ladder ranks places, and a gazetteer also has to rank a
/// motorway against a footpath and a lake against a spring. Lower is more prominent, and it
/// is a zoom, so it also decides which tier of the archive holds the entry.
pub(crate) fn prominence(feature: &FeatureRef<'_>, kind: Kind) -> u8 {
    let value = |key: &str| {
        feature
            .get(key)
            .and_then(|value| value.as_str().map(str::to_owned))
    };
    match kind {
        Kind::Place => place(feature),
        Kind::Administrative => match number(feature, "admin_level").unwrap_or(8.0) {
            level if level <= 2.0 => 2,
            level if level <= 4.0 => 5,
            level if level <= 6.0 => 7,
            level if level <= 8.0 => 9,
            _ => 12,
        },
        Kind::Street => match value("highway").as_deref() {
            Some("motorway" | "trunk") => 7,
            Some("primary") => 9,
            Some("secondary") => 11,
            Some("tertiary") => 12,
            Some("residential" | "unclassified" | "living_street" | "pedestrian") => 14,
            Some("service" | "track" | "footway" | "path" | "cycleway" | "steps") => 16,
            _ => 15,
        },
        Kind::Natural => match value("natural").as_deref() {
            Some("peak" | "volcano") => peak(feature),
            Some("glacier") => 9,
            Some("water" | "bay" | "strait") => 10,
            Some("wood" | "forest" | "scrub" | "heath" | "grassland") => 12,
            // A river is a landmark; a stream is not, and neither is anything unnamed
            // by the list above.
            _ => {
                if value("waterway").as_deref() == Some("river") {
                    9
                } else {
                    13
                }
            }
        },
        // A station is what a stranger navigates by; a cafe is not.
        Kind::Poi => {
            if is_station(feature) || value("amenity").as_deref() == Some("hospital") {
                11
            } else if feature.has("tourism") || feature.has("historic") {
                14
            } else {
                15
            }
        }
        Kind::Other => 16,
    }
}

/// The rank a place needs to be named at each zoom. The ladder halves roughly every zoom
/// while tiles quarter, so a place keeps its place for several zooms after it appears.
const LADDER: [(u8, f64); 13] = [
    (1, 3_000_000.0),
    (2, 3_000_000.0),
    (3, 3_000_000.0),
    (4, 1_000_000.0),
    (5, 500_000.0),
    (6, 250_000.0),
    (7, 120_000.0),
    (8, 60_000.0),
    (9, 30_000.0),
    (10, 12_000.0),
    (11, 5_000.0),
    (12, 1_500.0),
    (13, 400.0),
];

/// What a place is worth, as the zoom its rank first earns it.
///
/// The same shape as the basemap's ladder, and for the same reason: names should arrive at
/// a pace a reader can follow.
fn place(feature: &FeatureRef<'_>) -> u8 {
    let population = number(feature, "population").unwrap_or(0.0);
    let class = match feature.get("place").and_then(|value| value.as_str()) {
        Some("country") => 10_000_000.0,
        Some("state" | "region" | "province") => 1_000_000.0,
        Some("district" | "county") => 200_000.0,
        Some("municipality" | "city") => 50_000.0,
        Some("town" | "suburb") => 5_000.0,
        Some("quarter") => 2_000.0,
        Some("neighbourhood") => 1_000.0,
        Some("village") => 500.0,
        Some("hamlet") => 100.0,
        Some("isolated_dwelling") => 20.0,
        Some("locality") => 10.0,
        _ => 0.0,
    };
    let capital = if feature.has("capital") { 4.0 } else { 1.0 };
    let notable = if feature.has("wikipedia") || feature.has("wikidata") {
        1.5
    } else {
        1.0
    };
    let rank = population.max(class) * capital * notable;

    LADDER
        .iter()
        .find(|(_, needed)| rank >= *needed)
        .map_or(14, |(zoom, _)| *zoom)
}

/// A summit is worth its height: the ones a country knows by name are the high ones.
fn peak(feature: &FeatureRef<'_>) -> u8 {
    match number(feature, "ele").unwrap_or(0.0) {
        height if height >= 4_000.0 => 7,
        height if height >= 3_000.0 => 9,
        height if height >= 2_000.0 => 11,
        _ => 12,
    }
}

/// A value read as a number, as mappers write them: text, with a comma for a decimal point
/// now and then, and sometimes a unit after it.
pub(crate) fn number(feature: &FeatureRef<'_>, key: &str) -> Option<f64> {
    match feature.get(key)? {
        ValueRef::String(text) => {
            let text = text.trim().replace(',', ".");
            let end = text
                .char_indices()
                .find(|(index, c)| !(c.is_ascii_digit() || *c == '.' || (*index == 0 && *c == '-')))
                .map_or(text.len(), |(index, _)| index);
            text[..end].parse().ok()
        }
        other => other.as_f64(),
    }
}

#[cfg(test)]
mod tests {
    use arpentry_collection::{Collection, CollectionWriter, Feature, Value};
    use geo::point;

    use super::*;

    /// Classification reads a stored feature, so a test needs one: a collection of exactly
    /// one, which is the cheapest way to get a `FeatureRef`.
    fn stored(tags: &[(&str, &str)]) -> (tempfile::TempDir, Collection) {
        let directory = tempfile::tempdir().expect("a directory");
        let mut writer = CollectionWriter::create(&directory.path().join("one")).expect("a writer");
        let feature = tags.iter().fold(
            Feature::new(point!(x: 0.0, y: 0.0).into()),
            |feature, (key, value)| feature.with(key, Value::from(*value)),
        );
        writer.add(1, &feature).expect("added");
        let collection = writer.finish(None).expect("finished");
        (directory, collection)
    }

    fn with<T>(tags: &[(&str, &str)], f: impl Fn(&FeatureRef<'_>) -> T) -> T {
        let (_directory, collection) = stored(tags);
        let feature = collection.iter().next().expect("the one feature");
        f(&feature)
    }

    #[test]
    fn a_feature_is_what_its_most_specific_tag_says() {
        assert_eq!(with(&[("place", "village")], kind), Some(Kind::Place));
        assert_eq!(
            with(&[("highway", "residential")], kind),
            Some(Kind::Street)
        );
        assert_eq!(with(&[("natural", "peak")], kind), Some(Kind::Natural));
        assert_eq!(with(&[("amenity", "cafe")], kind), Some(Kind::Poi));
        assert_eq!(
            with(&[("boundary", "administrative")], kind),
            Some(Kind::Administrative)
        );
        // A village that also has a tourism tag is a village.
        assert_eq!(
            with(&[("place", "village"), ("tourism", "attraction")], kind),
            Some(Kind::Place)
        );
        // A bus stop carries `highway` and is not a street.
        assert_eq!(with(&[("highway", "bus_stop")], kind), Some(Kind::Poi));
        // A listing says what it is in its source's word, and is a point of interest.
        assert_eq!(
            with(&[(crate::LISTED, "home_service")], kind),
            Some(Kind::Poi)
        );
        // Nothing that says what it is.
        assert_eq!(with(&[("source", "survey")], kind), None);
    }

    #[test]
    fn an_address_is_not_an_entry() {
        // Nothing here says what the thing is, only where it is, so it falls through --
        // with or without a name on it.
        assert_eq!(with(&[("addr:housenumber", "12")], kind), None);
        assert_eq!(
            with(&[("addr:housenumber", "12"), ("name", "Villa Rosa")], kind),
            None
        );
        // A named building says it is a building, so it is kept for the name.
        assert_eq!(
            with(
                &[
                    ("addr:housenumber", "12"),
                    ("building", "house"),
                    ("name", "Villa Rosa")
                ],
                kind
            ),
            Some(Kind::Other)
        );
    }

    #[test]
    fn every_spelling_keys_the_entry_and_the_official_one_leads() {
        let found = with(
            &[
                ("name", "Genève"),
                ("name:de", "Genf"),
                ("name:it", "Ginevra"),
                ("alt_name", "Geneva"),
                ("place", "city"),
            ],
            names,
        );
        assert_eq!(found[0], "Genève");
        for expected in ["Genf", "Ginevra", "Geneva"] {
            assert!(
                found.contains(&expected.to_owned()),
                "{expected} is missing"
            );
        }
    }

    #[test]
    fn a_language_names_the_feature_and_a_note_about_the_name_does_not() {
        for key in [
            "name",
            "name:de",
            "name:gsw-CH-ZH",
            "name:zh-Latn-pinyin",
            "name:Mundart",
            "name:abbreviation",
            "name:simple",
            "name:-1571",
            "alt_name",
            "old_name",
        ] {
            assert!(is_name(key), "{key} names the feature");
        }
        for key in [
            "name:etymology",
            "name:etymology:wikidata",
            "name:prefix",
            "name:left",
            "name:right",
            "name:source",
            "name:pronunciation",
            "name:wikipedia",
            "name:description:de",
            "names",
            "addr:street",
        ] {
            assert!(!is_name(key), "{key} does not name the feature");
        }
    }

    #[test]
    fn a_name_repeated_across_keys_is_kept_once() {
        let found = with(&[("name", "Bern"), ("name:de", "Bern")], names);
        assert_eq!(found, ["Bern"]);
    }

    #[test]
    fn prominence_ranks_a_city_above_a_village_and_a_motorway_above_a_path() {
        let of = |tags: &[(&str, &str)]| {
            with(tags, |f| {
                let kind = kind(f).expect("a kind");
                prominence(f, kind)
            })
        };
        assert!(of(&[("place", "city"), ("population", "400000")]) < of(&[("place", "village")]));
        assert!(of(&[("highway", "motorway")]) < of(&[("highway", "path")]));
        assert!(of(&[("natural", "peak"), ("ele", "4478")]) < of(&[("natural", "peak")]));
        assert!(of(&[("railway", "station")]) < of(&[("amenity", "cafe")]));
        // A country is in the tier every reader reads.
        assert!(of(&[("place", "country"), ("population", "8000000")]) <= 3);
    }

    #[test]
    fn reads_numbers_as_mappers_write_them() {
        let of = |tags: &[(&str, &str)]| with(tags, |f| number(f, "ele"));
        assert_eq!(of(&[("ele", "4478")]), Some(4478.0));
        assert_eq!(of(&[("ele", "1200,5 m")]), Some(1200.5));
        assert_eq!(of(&[("ele", "high")]), None);
    }
}
