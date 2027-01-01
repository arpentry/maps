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

use arpentry_collection::{Collection, Feature, FeatureRef, Rect, Value, ValueRef, mercator};
use arpentry_index::RTree;
use arpentry_search::{Entry, Kind, normalize};
use geo::{Geometry, Point};

use crate::classify;
use crate::details::item;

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

/// Those of `entries`, the ones an archive is built from, that are one of `landmarks`, each
/// as the world knows it: with the names it has anywhere added to the map's, and as
/// prominent as its fame is worth, or as it was where that is more.
///
/// What [`arpentry_search::build`] takes beside the entries themselves, and
/// [`arpentry_search::rebuild`] with the entries of the archive it is given. A landmark the
/// map does not hold, or holds as a town or a street, is left out. An entry that is two --
/// a castle and the museum in it -- is the better known.
///
/// One pass over the entries, in any order, which holds none of them but the one each
/// landmark is so far.
#[must_use]
pub fn known(landmarks: &Collection, entries: impl IntoIterator<Item = Entry>) -> Vec<Entry> {
    let mut sought: Vec<Sought> = landmarks
        .iter()
        .filter_map(|landmark| Sought::new(&landmark))
        .collect();
    let mut around = RTree::new();
    let mut linked = HashMap::new();
    for (at, landmark) in sought.iter().enumerate() {
        around.insert(landmark.around, at);
        linked.insert(landmark.item, at);
    }

    for entry in entries {
        if entry.kind == Kind::Street {
            continue;
        }
        let here = Rect::point(entry.point);
        // By its item wherever it is, and not around a point alone: Wikidata's point of a
        // river is its mouth and a map's is somewhere along it, which for the Aare is 74 km
        // away. Nothing else is that far from itself.
        let item = entry.details.identifiers.wikidata;
        let far = item
            .and_then(|item| linked.get(&item).copied())
            .filter(|_| entry.is_place() || entry.kind == Kind::Natural)
            .filter(|&at| !sought[at].around.contains(here));
        let mut near = around.search(here).map(|(_, at)| *at).chain(far).peekable();
        if near.peek().is_none() {
            continue;
        }
        let keys: Vec<String> = entry.names.iter().map(|name| normalize(name)).collect();
        for at in near {
            sought[at].consider(&entry, &keys);
        }
    }

    let mut found: Vec<(i64, Entry)> = sought
        .into_iter()
        .filter_map(|landmark| Some((landmark.sitelinks, landmark.found()?)))
        .collect();
    found.sort_by_key(|(sitelinks, entry)| (entry.feature, Reverse(*sitelinks)));
    found.dedup_by_key(|(_, entry)| entry.feature);
    found.into_iter().map(|(_, entry)| entry).collect()
}

/// A landmark looked for among the entries, and what of it has been seen.
///
/// It is, of the entries that go by one of its names, the nearest that links to its item,
/// or else the nearest around it that links to none; and where nothing around it goes by
/// its name, the nearest there that links to its item.
///
/// The name before the link, since a seminar in Bern links to the museum beside it. Then the
/// link, since a map calls the university of Zürich by the name of its main building.
///
/// It is none where its name means something else there:
///
/// - a town or a boundary, which the map says is the item, or has its name: Wikidata's
///   Zermatt is then the village, which its own tags rank, and not the station called
///   Zermatt in it;
/// - a chain, where a branch of it has the name: a reader who types `migros` wants the
///   nearest, and not its head office.
struct Sought {
    item: u64,
    point: [f64; 2],
    /// What lies within [`REACH`] of it.
    around: Rect,
    sitelinks: i64,
    prominence: u8,
    names: Vec<String>,
    keys: HashSet<String>,
    best: Option<(Entry, Rank)>,
    /// Whether anything around it has its name, though it link to another item: the name is
    /// then that one's.
    has_namesake: bool,
    /// Whether its name means something else there.
    is_other: bool,
}

impl Sought {
    /// The landmark a feature of the collection is, or `None` for one too few write about.
    fn new(landmark: &FeatureRef<'_>) -> Option<Self> {
        let Some(ValueRef::Integer(sitelinks)) = landmark.get(SITELINKS) else {
            return None;
        };
        let (_, prominence) = FAME.into_iter().find(|(least, _)| sitelinks >= *least)?;
        let item = item(landmark.get("wikidata")?.as_str()?)?;
        let Geometry::Point(at) = landmark.geometry() else {
            return None;
        };
        // Web Mercator stretches a distance by one over the cosine of the latitude.
        let [_, lat] = mercator::to_degrees(at.x(), at.y());
        let reach = REACH / lat.to_radians().cos();
        let names = classify::names(landmark);
        Some(Self {
            item,
            point: [at.x(), at.y()],
            around: Rect::new(
                [at.x() - reach, at.y() - reach],
                [at.x() + reach, at.y() + reach],
            ),
            sitelinks,
            prominence,
            keys: names.iter().map(|name| normalize(name)).collect(),
            names,
            best: None,
            has_namesake: false,
            is_other: false,
        })
    }

    /// Takes in an entry around the landmark or linked to it, which goes by `keys`.
    fn consider(&mut self, entry: &Entry, keys: &[String]) {
        let link = entry.details.identifiers.wikidata;
        let is_linked = link == Some(self.item);
        let is_named = keys.iter().any(|key| self.keys.contains(key));
        // A named spot of a few houses, or of none, is no town: there is one called
        // Stonehenge around the stones. Nor is it the landmark: known from anywhere, it
        // would be read as a town is, by any word of its names.
        let is_spot = matches!(entry.kind, Kind::Place | Kind::Administrative) && !entry.is_place();
        if is_spot || !(is_named || is_linked) {
            return;
        }
        self.has_namesake |= is_named;
        if entry.is_place() || (!is_linked && self.has_branch(entry)) {
            self.is_other = true;
            return;
        }
        let distance = (entry.point[0] - self.point[0]).hypot(entry.point[1] - self.point[1]);
        let is_near = self.around.contains(Rect::point(entry.point));
        if (link.is_some() && !is_linked) || !(is_named || is_near) {
            return;
        }
        let rank = Rank {
            unnamed: !is_named,
            unlinked: link.is_none(),
            distance,
            feature: entry.feature,
        };
        if self
            .best
            .as_ref()
            .is_none_or(|(_, held)| rank.is_before(held))
        {
            self.best = Some((entry.clone(), rank));
        }
    }

    /// Whether an entry is a branch of the chain the landmark is, and not of some other: the
    /// bicycles for hire at the Atomium are at a stand called Atomium, and are Villo!'s.
    fn has_branch(&self, entry: &Entry) -> bool {
        let brand = entry.details.brand.as_deref().map(normalize);
        brand.is_some_and(|brand| self.keys.contains(&brand))
            || entry.details.identifiers.brand.contains(&self.item)
    }

    /// The entry it is, as the world knows it, once every entry has been seen.
    fn found(self) -> Option<Entry> {
        let (mut entry, rank) = self.best?;
        if self.is_other || (rank.unnamed && self.has_namesake) {
            return None;
        }
        entry.prominence = entry.prominence.min(self.prominence);
        for name in self.names {
            if !entry.names.contains(&name) {
                entry.names.push(name);
            }
        }
        Some(entry)
    }
}

/// What decides between two entries that may be a landmark, in the order it does.
struct Rank {
    unnamed: bool,
    unlinked: bool,
    distance: f64,
    /// Breaks a tie, so that two builds agree.
    feature: u64,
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

#[cfg(test)]
mod tests {
    use std::path::Path;

    use arpentry_collection::CollectionWriter;

    use super::*;
    use crate::{FEATURE, KIND, PLACES, PROMINENCE, entries as read};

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

    /// The same, as prominent as a town is and not a shop.
    fn ranked(prominence: i64, place: Feature) -> Feature {
        place.with(PROMINENCE, Value::Integer(prominence))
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
        known(&landmarks, read(&stored(directory.path(), PLACES, places)))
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
            ranked(11, place(2, "Zermatt", "place", 500.0, None)),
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
    fn what_is_of_another_brand_is_not_a_branch() {
        let stand = place(1, "Tour Eiffel", "poi", 90.0, None).with("brand", Value::from("Vélib"));
        let places = [stand, place(2, "Tour Eiffel", "other", 10.0, None)];
        assert_eq!(found(&[tower(190)], &places), [(2, 6)]);
    }

    #[test]
    fn a_named_spot_is_neither_a_town_nor_the_landmark() {
        // Of prominence 14, as the places here are, where a village is of 13.
        let spot = place(1, "Tour Eiffel", "place", 1.0, None);
        let places = [spot, place(2, "Tour Eiffel", "poi", 90.0, None)];
        assert_eq!(found(&[tower(190)], &places), [(2, 6)]);
        // Not even where the map says it is.
        let square = place(1, "Tour Eiffel", "place", 1.0, Some("Q243"));
        assert_eq!(found(&[tower(190)], &[square]), []);
    }

    #[test]
    fn a_district_the_map_links_to_is_not_the_station_of_its_name() {
        let lenzburg = landmark(660_494, TOWER, 34, [("de", "Lenzburg")]);
        let places = [
            place(1, "Lenzburg", "poi", 10.0, None),
            ranked(
                10,
                place(
                    2,
                    "Bezirk Lenzburg",
                    "administrative",
                    3_600.0,
                    Some("Q660494"),
                ),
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
