//! What the world knows by name, found among a map's entries.
//!
//! The tags of a tower say that it is one and not that anyone has heard of it, so by them
//! the Eiffel Tower matters as much as a village museum, and a reader in Lisbon who types
//! its name is answered with what is called something like it nearer by. Wikidata says which
//! things many wikis write about, and where. Each is looked for among the entries around
//! its point, by its name and by its item where the map links to one -- Overture's places
//! link to none -- and the entry that is it is written once more, with the
//! prominence its fame is worth and every name the world has for it, for who gives its name.
//! The entry itself stays as the map has it. Ranked with the cities for whatever was typed,
//! a landmark answered what was half typed or mistyped from five places in Switzerland one
//! time in twenty, in place of what was near.
//!
//! Applied as the archive is written and not in the recipes: which entry is the landmark is
//! known only once all of them are, and a landmark learnt or judged anew is then an index
//! written again and not a planet derived again.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use arpentry_collection::{
    Collection, Feature, FeatureRef, Rect, Value, ValueRef, Zooms, mercator,
};
use arpentry_search::{Entry, Kind, normalize};
use geo::{Geometry, Point};
use rayon::prelude::*;

use crate::{ADDRESSES, FEATURE, KIND, classify, intake};

/// The collection of landmarks the index reads beside [`PLACES`](crate::PLACES).
pub const LANDMARKS: &str = "landmarks";

/// How many wikis write about a landmark.
const SITELINKS: &str = "_sitelinks";

/// How many wikis write about a thing for it to matter as much as the zoom beside it says,
/// most first.
///
/// As much as a city of a quarter of a million, of a hundred thousand and of sixty thousand
/// (`classify`). A starting point for the query set to argue with, as the weights of the
/// ranking are.
const FAME: [(i64, u8); 3] = [(100, 6), (50, 7), (LEAST_SITELINKS as i64, 8)];

/// The fewest wikis that make a landmark of what they write about.
pub const LEAST_SITELINKS: u8 = 20;

/// How far, in metres on the ground, an entry may lie from where Wikidata puts a landmark
/// and be it.
///
/// A palace's gardens and its front door are this far apart, and so are two people's ideas
/// of where a mountain is. The name has to agree as well, so what this admits wrongly is
/// another thing of the same name in the same quarter, and the nearest of those is taken.
const REACH: f64 = 1_000.0;

/// A landmark as the [`LANDMARKS`] collection stores it: the Wikidata item it is, its point
/// in degrees, how many wikis write about it, and its names, each with its language.
#[must_use]
pub fn landmark<'a>(
    item: u64,
    [lon, lat]: [f64; 2],
    sitelinks: usize,
    names: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Feature {
    let [x, y] = mercator::from_degrees(lon, lat);
    let feature = Feature::new(Point::new(x, y).into())
        .with("wikidata", Value::from(format!("Q{item}")))
        .with(
            SITELINKS,
            Value::Integer(i64::try_from(sitelinks).unwrap_or(i64::MAX)),
        );
    names
        .into_iter()
        .fold(feature, |feature, (language, name)| {
            feature.with(&format!("name:{language}"), Value::from(name))
        })
}

/// The entries of `collections`, those an archive is to be built from, that are one of
/// `landmarks`, each as the world knows it: with the names it has anywhere added to the
/// map's, and as prominent as its fame is worth, or as it was where that is more.
///
/// What [`arpentry_search::build`] takes beside the entries themselves. A landmark the map
/// does not hold, or holds as a town or a street, is left out. An entry that is two -- a
/// castle and the museum in it -- is the better known.
#[must_use]
pub fn known(landmarks: &Collection, collections: &[Collection]) -> Vec<Entry> {
    // An address is called by its number: no landmark is one, and there are more of them
    // than of everything else.
    let places: Vec<&Collection> = collections
        .iter()
        .filter(|collection| collection.name() != ADDRESSES)
        .collect();
    let items: HashSet<&str> = landmarks
        .iter()
        .filter_map(|landmark| text(&landmark, "wikidata"))
        .collect();
    let linked = linked(&items, &places);

    let mut found: Vec<(i64, Entry)> = landmarks
        .par_iter()
        .filter_map(|landmark| {
            let sitelinks = integer(&landmark, SITELINKS)?;
            let (_, prominence) = FAME.into_iter().find(|(least, _)| sitelinks >= *least)?;
            let names = classify::names(&landmark);
            let mut entry = intake::entry(&stands_for(&landmark, &names, &places, &linked)?)?;
            entry.prominence = entry.prominence.min(prominence);
            for name in names {
                if !entry.names.contains(&name) {
                    entry.names.push(name);
                }
            }
            Some((sitelinks, entry))
        })
        .collect();
    found.sort_by_key(|(sitelinks, entry)| (entry.feature, Reverse(*sitelinks)));
    found.dedup_by_key(|(_, entry)| entry.feature);
    found.into_iter().map(|(_, entry)| entry).collect()
}

/// The entries of the map that link to an item, by its number.
///
/// Looked up by item and not around a point, since Wikidata's point of a river is its mouth
/// and a map's is somewhere along it, which for the Aare is 74 km away.
type Linked<'a> = HashMap<&'a str, Vec<FeatureRef<'a>>>;

fn linked<'a>(items: &HashSet<&str>, places: &[&'a Collection]) -> Linked<'a> {
    let found: Vec<(&str, FeatureRef<'_>)> = places
        .par_iter()
        .flat_map(|places| places.par_iter())
        .filter_map(|entry| {
            let item = text(&entry, "wikidata").filter(|item| items.contains(item))?;
            Some((item, entry))
        })
        .collect();
    let mut linked = Linked::new();
    for (item, entry) in found {
        linked.entry(item).or_default().push(entry);
    }
    linked
}

/// The entry that is this landmark: of those that go by one of its names, the nearest that
/// links to its item, or else the nearest around it that links to none; and where nothing
/// around it goes by its name, the nearest there that links to its item.
///
/// The name before the link, since a seminar in Bern links to the museum beside it. Then the
/// link, since a map calls the university of Zürich by the name of its main building.
///
/// None where its name means something else there:
///
/// - a town or a boundary, which the map says is the item, or has its name: Wikidata's
///   Zermatt is then the village, which its own tags rank, and not the station called
///   Zermatt in it;
/// - a chain, where a branch of it has the name: a reader who types `migros` wants the
///   nearest, and not its head office.
fn stands_for<'a>(
    landmark: &FeatureRef<'_>,
    names: &[String],
    places: &[&'a Collection],
    linked: &Linked<'a>,
) -> Option<FeatureRef<'a>> {
    let item = text(landmark, "wikidata")?;
    let at = point(landmark)?;
    // Web Mercator stretches a distance by one over the cosine of the latitude.
    let [_, lat] = mercator::to_degrees(at.x(), at.y());
    let reach = REACH / lat.to_radians().cos();
    let around = Rect::new(
        [at.x() - reach, at.y() - reach],
        [at.x() + reach, at.y() + reach],
    );

    let itself = linked.get(item).map_or(&[][..], Vec::as_slice);
    if itself.iter().any(is_settled) {
        return None;
    }
    let far = itself
        .iter()
        .copied()
        .filter(|entry| kind(entry) == Kind::Natural);
    let near = places
        .iter()
        .flat_map(|places| places.query(around, Zooms::ALL));

    let keys: HashSet<String> = names.iter().map(|name| normalize(name)).collect();
    let mut best: Option<(FeatureRef<'a>, Rank)> = None;
    // Counted though it links to another item: the name is then that one's.
    let mut has_namesake = false;
    for entry in far.chain(near) {
        let is_named = classify::names(&entry)
            .iter()
            .any(|name| keys.contains(&normalize(name)));
        let link = text(&entry, "wikidata");
        if !(is_named || link == Some(item)) || kind(&entry) == Kind::Street {
            continue;
        }
        has_namesake |= is_named;
        if is_settled(&entry) || (link != Some(item) && is_branch(&entry)) {
            return None;
        }
        if link.is_some_and(|link| link != item) {
            continue;
        }
        let Some(to) = point(&entry) else {
            continue;
        };
        let distance = (to.x() - at.x()).hypot(to.y() - at.y());
        if !is_named && distance > reach {
            continue;
        }
        let rank = Rank {
            unnamed: !is_named,
            unlinked: link.is_none(),
            distance,
            feature: integer(&entry, FEATURE),
        };
        if best.as_ref().is_none_or(|(_, held)| rank.is_before(held)) {
            best = Some((entry, rank));
        }
    }
    best.filter(|(_, rank)| !(rank.unnamed && has_namesake))
        .map(|(entry, _)| entry)
}

/// What decides between two entries that may be a landmark, in the order it does.
struct Rank {
    unnamed: bool,
    unlinked: bool,
    distance: f64,
    /// Breaks a tie, so that two builds agree.
    feature: Option<i64>,
}

impl Rank {
    fn is_before(&self, other: &Self) -> bool {
        self.unnamed
            .cmp(&other.unnamed)
            .then(self.unlinked.cmp(&other.unlinked))
            .then(self.distance.total_cmp(&other.distance))
            .then(self.feature.cmp(&other.feature))
            .is_lt()
    }
}

fn is_settled(entry: &FeatureRef<'_>) -> bool {
    matches!(kind(entry), Kind::Place | Kind::Administrative)
}

fn is_branch(entry: &FeatureRef<'_>) -> bool {
    entry.get("brand").is_some() || entry.get("brand:wikidata").is_some()
}

fn point(feature: &FeatureRef<'_>) -> Option<Point> {
    match feature.geometry() {
        Geometry::Point(point) => Some(point),
        _ => None,
    }
}

fn kind(entry: &FeatureRef<'_>) -> Kind {
    Kind::named(text(entry, KIND).unwrap_or("other"))
}

fn text<'a>(feature: &FeatureRef<'a>, key: &str) -> Option<&'a str> {
    feature.get(key).and_then(|value| value.as_str())
}

fn integer(feature: &FeatureRef<'_>, key: &str) -> Option<i64> {
    match feature.get(key) {
        Some(ValueRef::Integer(value)) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use arpentry_collection::CollectionWriter;

    use super::*;
    use crate::{PLACES, PROMINENCE};

    const TOWER: [f64; 2] = [2.2945, 48.8584];

    fn stored(directory: &Path, name: &str, features: &[Feature]) -> Collection {
        let mut writer = CollectionWriter::create(&directory.join(name)).expect("a writer");
        for (id, feature) in (1..).zip(features) {
            writer.add(id, feature).expect("added");
        }
        writer.finish(None).expect("finished")
    }

    /// An entry this many metres east of the tower, as the recipes write one.
    fn place(feature: i64, name: &str, kind: &str, metres: f64, item: Option<&str>) -> Feature {
        let [x, y] = mercator::from_degrees(TOWER[0], TOWER[1]);
        let east = metres / TOWER[1].to_radians().cos();
        Feature::new(Point::new(x + east, y).into())
            .with("name", Value::from(name))
            .with(KIND, Value::from(kind))
            .with(PROMINENCE, Value::Integer(14))
            .with(FEATURE, Value::Integer(feature))
            .with("wikidata", item.map(Value::from))
    }

    fn tower(sitelinks: usize) -> Feature {
        let names = [("en", "Eiffel Tower"), ("fr", "tour Eiffel")];
        landmark(243, TOWER, sitelinks, names)
    }

    /// Those of `places` that are one of `landmarks`, each by its feature and what it is
    /// worth.
    fn found(landmarks: &[Feature], places: &[Feature]) -> Vec<(u64, u8)> {
        let entries = entries(landmarks, places);
        let found = entries
            .iter()
            .map(|entry| (entry.feature, entry.prominence));
        found.collect()
    }

    fn entries(landmarks: &[Feature], places: &[Feature]) -> Vec<Entry> {
        let directory = tempfile::tempdir().expect("a directory");
        let landmarks = stored(directory.path(), LANDMARKS, landmarks);
        known(&landmarks, &[stored(directory.path(), PLACES, places)])
    }

    #[test]
    fn a_landmark_takes_the_prominence_and_the_names_the_world_gives_it() {
        let entries = entries(&[tower(190)], &[place(1, "Tour Eiffel", "poi", 20.0, None)]);
        assert_eq!(entries[0].prominence, 6);
        // Shown by the map's name, found by the world's.
        assert_eq!(
            entries[0].names,
            ["Tour Eiffel", "Eiffel Tower", "tour Eiffel"]
        );
    }

    #[test]
    fn fame_is_worth_more_the_more_wikis_write() {
        let place = [place(1, "Tour Eiffel", "poi", 0.0, None)];
        assert_eq!(found(&[tower(19)], &place), []);
        for (sitelinks, prominence) in [(20, 8), (50, 7), (100, 6)] {
            assert_eq!(found(&[tower(sitelinks)], &place), [(1, prominence)]);
        }
    }

    #[test]
    fn of_two_by_its_name_the_nearest_is_the_landmark() {
        let places = [
            place(1, "Tour Eiffel", "poi", 400.0, None),
            place(2, "Tour Eiffel", "other", 10.0, None),
            place(3, "Café de la Tour", "poi", 1.0, None),
        ];
        assert_eq!(found(&[tower(190)], &places), [(2, 6)]);
    }

    #[test]
    fn what_links_to_the_item_is_the_landmark_before_what_is_nearer() {
        let places = [
            place(1, "Tour Eiffel", "poi", 10.0, None),
            place(2, "Eiffel Tower", "poi", 400.0, Some("Q243")),
            place(3, "Tour Eiffel", "poi", 1.0, Some("Q1")),
        ];
        assert_eq!(found(&[tower(190)], &places), [(2, 6)]);
    }

    #[test]
    fn what_links_to_the_item_and_has_another_name_is_not_the_landmark() {
        let places = [
            place(1, "Boutique de la tour", "poi", 1.0, Some("Q243")),
            place(2, "Tour Eiffel", "poi", 40.0, None),
        ];
        assert_eq!(found(&[tower(190)], &places), [(2, 6)]);
    }

    #[test]
    fn what_links_to_the_item_is_the_landmark_where_nothing_else_has_its_name() {
        let main = place(1, "Zentrum", "poi", 90.0, Some("Q243"));
        assert_eq!(found(&[tower(190)], std::slice::from_ref(&main)), [(1, 6)]);
        // The tower is there, and the map says it is another item.
        let other = place(2, "Tour Eiffel", "poi", 10.0, Some("Q1"));
        assert_eq!(found(&[tower(190)], &[main, other]), []);
    }

    #[test]
    fn a_town_is_not_the_station_called_by_its_name() {
        let zermatt = landmark(68_103, TOWER, 60, [("de", "Zermatt")]);
        let places = [
            place(1, "Zermatt", "poi", 10.0, None),
            place(2, "Zermatt", "place", 500.0, None),
        ];
        assert_eq!(found(&[zermatt], &places), []);
    }

    #[test]
    fn a_river_is_found_by_its_item_however_far_along_it_is_written() {
        let aare = landmark(1_675, TOWER, 75, [("de", "Aare")]);
        let places = [
            place(1, "Aare", "natural", 74_000.0, Some("Q1675")),
            // What a post office links to is the company, and there are thousands.
            place(2, "Aare", "poi", 20_000.0, Some("Q1675")),
        ];
        assert_eq!(found(&[aare], &places), [(1, 7)]);
    }

    #[test]
    fn a_name_a_branch_goes_by_is_the_chain_and_not_its_head_office() {
        let migros = landmark(680_727, TOWER, 28, [("de", "Migros")]);
        let office = place(1, "Migros", "other", 10.0, None);
        let branch = place(2, "Migros", "poi", 300.0, None).with("brand", Value::from("Migros"));
        assert_eq!(
            found(std::slice::from_ref(&migros), std::slice::from_ref(&office)),
            [(1, 8)]
        );
        assert_eq!(found(&[migros], &[office, branch]), []);
    }

    #[test]
    fn a_district_the_map_links_to_is_not_the_station_of_its_name() {
        let lenzburg = landmark(660_494, TOWER, 34, [("de", "Lenzburg")]);
        let places = [
            place(1, "Lenzburg", "poi", 10.0, None),
            place(
                2,
                "Bezirk Lenzburg",
                "administrative",
                3_600.0,
                Some("Q660494"),
            ),
        ];
        assert_eq!(found(&[lenzburg], &places), []);
    }

    #[test]
    fn an_entry_that_is_two_landmarks_is_the_better_known() {
        let museum = landmark(1, TOWER, 30, [("fr", "La Tour")]);
        let place =
            place(1, "La Tour", "poi", 10.0, None).with("alt_name", Value::from("Eiffel Tower"));
        assert_eq!(found(&[museum, tower(190)], &[place]), [(1, 6)]);
    }

    #[test]
    fn a_street_and_a_namesake_across_town_are_not_the_landmark() {
        let places = [
            place(1, "Tour Eiffel", "street", 10.0, None),
            place(2, "Tour Eiffel", "poi", 1_500.0, None),
        ];
        assert_eq!(found(&[tower(190)], &places), []);
    }
}
