//! The recipes that turn a source's points, lines and areas into the `places` collection.
//!
//! Steps 1 to 3 of `docs/search.md` §5, as five recipes, and a sixth where the source has
//! addresses that are points of their own:
//!
//! ```text
//! points ─┬─ places.outline            (join: the boundary that is a place's own)
//!         │       │
//! points ─┼───────┼─ places.{point,line,area}  (join: named, classified, with its
//! lines  ─┤       │            │                 municipality)
//! areas  ─┘       │            └─ places        (whole: the segments of one street
//!                 │                              collapsed)
//! points ─────────┴─ places.address    (join: a number on a street, with its municipality)
//! ```
//!
//! The extraction and the locality lookup are one step, not two, because a `join` is a
//! `map` that can also look nearby: doing them apart would write a whole collection in
//! between for nothing. The merge has to be a `whole` recipe rather than a `partition`,
//! because a street that crosses a tile boundary is still one street and a seam there would
//! be two entries with the same name in the same town -- exactly what the merge exists to
//! remove.
//!
//! The outlines come first because a probe looks outward from a point: a place's node can
//! find the boundary around it that is the same thing, but a boundary cannot find its node.

use arpentry_collection::{Feature, FeatureRef, Rect, Value, ValueRef, Zooms, mercator};
use arpentry_generalize::label_point;
use arpentry_pipeline::{Outputs, Probes, Recipes, Stored};
use arpentry_search::{Kind, normalize};
use geo::{Geometry, Point};
use rayon::prelude::*;

use crate::{ADDRESSES, FEATURE, KIND, LOCALITY, PLACES, PROMINENCE, ZONE};
use crate::{classify, details};

/// Bumped whenever what these compute changes.
const VERSION: &str = "9";

/// What a gazetteer is built from: every point, line and area of a source, tagged as
/// OpenStreetMap tags them, and which source that is.
///
/// The areas are also where a municipality is looked up: a `boundary=administrative`
/// area with its `admin_level`, which is where a relation of OpenStreetMap's lands with its
/// rings assembled.
#[derive(Debug, Clone, Copy)]
pub struct Source {
    /// The collection of its points.
    pub points: &'static str,
    /// The collection of its lines.
    pub lines: &'static str,
    /// The collection of its areas.
    pub areas: &'static str,
    /// Whose features they are.
    pub origin: Origin,
}

impl Source {
    /// What `import_osm` writes.
    pub const OPENSTREETMAP: Self = Self {
        points: arpentry_import::POINTS,
        lines: arpentry_import::LINES,
        areas: arpentry_import::AREAS,
        origin: Origin::OpenStreetMap,
    };
}

/// Whose features a source's are. The tags say what a feature is whatever the source; what
/// differs is what no tag says: what a feature's identifier is, how a place's point and its
/// outline are known to be one thing, and where the addresses are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// OpenStreetMap's elements. A feature's identifier is its element's, a node and a
    /// boundary are one place when they are one Wikidata item, and an address is a tag of
    /// a building or of a shop, which is no entry (`docs/search.md` §8).
    OpenStreetMap,
    /// Overture's features. A feature's identifier is its position in the import, which
    /// names no element; every division is a point first, and the area of its name and
    /// level around it is its outline; and an address is a point of its own, each an entry
    /// in [`ADDRESSES`].
    Overture,
}

impl Origin {
    /// The identifier an entry carries for a feature, as a number a tag can hold.
    ///
    /// The import of OpenStreetMap stores a feature under its element's id shifted left by
    /// two with the element's kind, 0 to 2, in the low bits, which fits a signed 64-bit tag
    /// for every id OpenStreetMap has issued, and is what a page reads the element from.
    /// A feature of Overture's is no element, which its identifier says in the same two
    /// bits: 3, the kind no element has, above its position in the import. A page then
    /// links it to nothing, and the identifiers of the two sources never meet.
    fn feature(self, feature: &FeatureRef<'_>) -> i64 {
        self.identifier(feature.id())
    }

    /// The identifier an entry carries for the feature stored under `id`.
    fn identifier(self, id: u64) -> i64 {
        let id = i64::try_from(id).unwrap_or(0);
        match self {
            Self::OpenStreetMap => id,
            Self::Overture => (id << 2) | 3,
        }
    }

    /// Whether a point of this kind has an outline to look for.
    ///
    /// In OpenStreetMap only a settlement or a part of one: a node marking a canton or a
    /// county is the region's label, and the region is already a boundary. In Overture a
    /// region is a division like any other, a point with its area beside it, and left
    /// apart the two would be two answers for one canton.
    fn outlines(self, kind: Kind) -> bool {
        match self {
            Self::OpenStreetMap => kind == Kind::Place,
            Self::Overture => matches!(kind, Kind::Place | Kind::Administrative),
        }
    }

    /// What says a boundary is the place this point marks, or `None` for a point that
    /// says too little to be paired.
    ///
    /// OpenStreetMap says the two are one thing by giving them one Wikidata item -- Moscow's
    /// node and the region at level 4 are both Q649 -- and that, not their names, is what
    /// makes an outline: New York City's node lies in a state called New York, which is
    /// another item, and so another thing. Overture gives an area the identifier of its
    /// division, which the import does not keep, and a town is often two divisions there,
    /// the locality its point marks and the municipality its area outlines: Lausanne the
    /// city and Lausanne the commune. So the two are paired by what they do share: the
    /// name, and the level, a country's or a region's where the point says it is one and a
    /// municipality's otherwise, which is what keeps the city of New York from the state
    /// around it and Lausanne from the district named after it.
    fn twin<'a>(self, point: &FeatureRef<'a>) -> Option<Twin<'a>> {
        Some(match self {
            Self::OpenStreetMap => Twin::Item(text(point, "wikidata")?),
            Self::Overture => Twin::Named {
                name: text(point, "name")?,
                level: match level(point) {
                    0 => MUNICIPALITY,
                    level => level,
                },
            },
        })
    }
}

/// What a point and the boundary that is its outline have in common; see [`Origin::twin`].
#[derive(Clone, Copy)]
enum Twin<'a> {
    /// The Wikidata item both are.
    Item(&'a str),
    /// The name both have, and the level the boundary is at.
    Named { name: &'a str, level: u8 },
}

impl Twin<'_> {
    fn is(self, area: &FeatureRef<'_>) -> bool {
        match self {
            Self::Item(item) => text(area, "wikidata") == Some(item),
            Self::Named { name, level: at } => {
                level(area) == at && text(area, "name") == Some(name)
            }
        }
    }
}

/// The boundaries that are a place's own, each with the kind of place it outlines.
///
/// A city is often mapped twice: a node where its name is written, and the boundary of the
/// municipality it is. What says the two are one thing is the source's to say:
/// [`Origin::twin`].
const OUTLINES: &str = "places.outline";

/// The administrative level a municipality is mapped at. Below it lie the quarters and
/// neighbourhoods a city is divided into, which are not what an answer should name.
const MUNICIPALITY: u8 = 8;

/// The places whose outline is a municipality: what a locality names.
const SETTLEMENTS: [&str; 4] = ["city", "town", "village", "municipality"];

/// The boundary a candidate's locality is the name of, which the merge groups by.
///
/// Not the name: across the planet a name is many municipalities. Every place called
/// Springfield in a municipality called Springfield -- in Missouri, in Illinois, in
/// Massachusetts -- had one key, and the merge kept the most prominent of them alone. A
/// candidate's own tag, which the merge takes off what it returns.
const WHERE: &str = "_where";

/// The candidates of a source's points, of its lines and of its areas, which the merge
/// reads.
const CANDIDATES: [&str; 3] = ["places.point", "places.line", "places.area"];

/// The recipes that build the `places` collection of a source, and its [`ADDRESSES`] where
/// they are entries.
///
/// They read nothing but the source's three collections, so they belong to any map drawn
/// from it rather than to one map's document.
#[must_use]
pub fn recipes(source: Source) -> Recipes {
    let mut recipes = Recipes::new();

    // Reach is zero in the joins that only ask what holds a point: a boundary that
    // contains a point meets its envelope, so the feature's own envelope is the whole of
    // what the probe needs.
    recipes.join(
        OUTLINES,
        source.points,
        &[source.areas],
        0.0,
        VERSION,
        move |feature, probes| outline(feature, probes, source),
    );
    for (name, input) in CANDIDATES
        .into_iter()
        .zip([source.points, source.lines, source.areas])
    {
        recipes.join(
            name,
            input,
            &[source.areas, OUTLINES],
            0.0,
            VERSION,
            move |feature, probes| candidate(feature, probes, source),
        );
    }
    recipes.whole_stored(PLACES, &CANDIDATES, VERSION, merge);

    // Not through the merge, which holds every candidate at once: there are an order of
    // magnitude more addresses than everything else, and none is another's segment.
    if source.origin == Origin::Overture {
        recipes.join(
            ADDRESSES,
            source.points,
            &[source.areas, OUTLINES, source.points],
            SAME_ADDRESS,
            VERSION,
            move |feature, probes| address(feature, probes, source),
        );
    }

    recipes
}

/// The outline of the place a point marks: the deepest administrative boundary around it
/// that is the same thing, copied with its level, its identifier and the kind of place the
/// point says it is.
///
/// Which points have one, and what makes a boundary the same thing, are the source's to
/// say: [`Origin::outlines`] and [`Origin::twin`].
fn outline(feature: &FeatureRef<'_>, probes: &Probes<'_>, source: Source) -> Option<Feature> {
    if !source.origin.outlines(classify::kind(feature)?) {
        return None;
    }
    let place = text(feature, "place")?;
    let twin = source.origin.twin(feature)?;
    let Geometry::Point(at) = feature.geometry() else {
        return None;
    };
    // Asked of the tags before any shape is decoded: most boundaries around a point are
    // other things.
    let same = |area: &FeatureRef<'_>| administrative(area) && twin.is(area);
    let area = probes
        .containing(source.areas, at, same)
        .max_by_key(level)?;
    Some(
        Feature::new(area.geometry())
            .with("admin_level", Value::Integer(i64::from(level(&area))))
            .with("place", Value::from(place))
            .with(FEATURE, Value::Integer(source.origin.feature(&area))),
    )
}

/// One named feature as a candidate entry: its names, what it is, how much it matters, one
/// point standing for it, the municipality it is in, and the tags its details are read from.
///
/// None for a boundary that is a place's outline: the place's point answers for it, where
/// its name is written, and one city is then one answer rather than a place and an
/// administrative area a few hundred metres apart.
fn candidate(feature: &FeatureRef<'_>, probes: &Probes<'_>, source: Source) -> Option<Feature> {
    let kind = classify::kind(feature)?;
    let names = classify::names(feature);
    if names.is_empty() {
        return None;
    }
    let at = label_point(&feature.geometry())?;
    let prominence = classify::prominence(feature, kind);

    let around = Around::of(at, probes, source);
    let id = source.origin.feature(feature);
    // A boundary's own point lies inside it, so a boundary that is an outline finds itself.
    if around.outlines.iter().any(|(boundary, _)| *boundary == id) {
        return None;
    }
    let locality = around.locality();

    // The time zone the hours are written in, from the deepest boundary that states one,
    // and only for a feature with hours: nothing else is read in it.
    let zone = feature
        .has("opening_hours")
        .then(|| {
            around
                .within
                .iter()
                .rev()
                .find_map(|boundary| boundary.zone.clone())
        })
        .flatten();

    // The names are carried as the tags they arrived as, so `arpentry cat` prints something
    // a person can read and choosing a language later needs no new intake. So are the tags
    // a reader reads about the entry once chosen, for the same reasons.
    let mut candidate = Feature::new(at.into())
        .with(KIND, Value::from(kind.name()))
        .with(PROMINENCE, Value::Integer(i64::from(prominence)))
        .with(FEATURE, Value::Integer(id))
        .with(LOCALITY, locality.map(|(_, name)| Value::from(name)))
        .with(
            WHERE,
            locality.map(|(boundary, _)| Value::Integer(boundary)),
        )
        .with(ZONE, zone.map(Value::from))
        .with_zooms(Zooms::new(prominence, Zooms::ALL.end()).unwrap_or(Zooms::ALL));
    for (key, value) in feature.tags() {
        if classify::is_name(key) || details::is_read(key) {
            candidate = candidate.with(key, value.to_owned());
        }
    }
    Some(candidate)
}

/// How prominent an address is: past every street, so that a street's name typed out is
/// answered with the street before the numbers along it.
const ADDRESS_PROMINENCE: u8 = 17;

/// How far apart, in Web Mercator metres, two points saying one number on one street may
/// lie and still be one address: the flats of a building, each published as an address of
/// its own at the building's door or a few metres from it. About 7 m on the ground at
/// Lausanne's latitude and 10 m at the equator, which is nearer than the next number
/// along a street stands.
const SAME_ADDRESS: f64 = 10.0;

/// The countries that write the number before the street, `12 Rue de la Gare`, by the code
/// `addr:country` gives them. The others write `Rue de la Gare 12`. Whichever way it is
/// written, it is found typed either way: a query matches the words of a name in any
/// order (`docs/search.md` §4).
const NUMBER_FIRST: [&str; 8] = ["AU", "CA", "FR", "GB", "IE", "LU", "NZ", "US"];

/// An address as an entry: a number on a street, named as a letter would be addressed to
/// it, with the municipality it is in.
///
/// An address is a point that says where it is and not what it is: a shop that gives its
/// address is a candidate, and found by its name. None either for an address said again
/// within [`SAME_ADDRESS`] by a point stored before it.
fn address(feature: &FeatureRef<'_>, probes: &Probes<'_>, source: Source) -> Option<Feature> {
    let number = text(feature, "addr:housenumber")?;
    let street = text(feature, "addr:street")?;
    if classify::kind(feature).is_some() {
        return None;
    }
    let Geometry::Point(at) = feature.geometry() else {
        return None;
    };
    let near = Rect::new(
        [at.x() - SAME_ADDRESS, at.y() - SAME_ADDRESS],
        [at.x() + SAME_ADDRESS, at.y() + SAME_ADDRESS],
    );
    let said_before = probes.query(source.points, near).any(|other| {
        other.id() < feature.id()
            && text(&other, "addr:housenumber") == Some(number)
            && text(&other, "addr:street") == Some(street)
    });
    if said_before {
        return None;
    }

    let name = written(street, number, text(feature, "addr:country"));
    let around = Around::of(at, probes, source);
    let mut address = Feature::new(at.into())
        .with("name", Value::from(name))
        .with(KIND, Value::from(Kind::Other.name()))
        .with(PROMINENCE, Value::Integer(i64::from(ADDRESS_PROMINENCE)))
        .with(FEATURE, Value::Integer(source.origin.feature(feature)))
        .with(
            LOCALITY,
            around.locality().map(|(_, name)| Value::from(name)),
        )
        .with_zooms(Zooms::new(ADDRESS_PROMINENCE, Zooms::ALL.end()).unwrap_or(Zooms::ALL));
    for (key, value) in feature.tags() {
        if key.starts_with("addr:") && details::is_read(key) {
            address = address.with(key, value.to_owned());
        }
    }
    Some(address)
}

/// A number on a street as its country writes it; see [`NUMBER_FIRST`].
fn written(street: &str, number: &str, country: Option<&str>) -> String {
    if country.is_some_and(|country| NUMBER_FIRST.contains(&country)) {
        format!("{number} {street}")
    } else {
        format!("{street} {number}")
    }
}

/// What lies around a point: the boundaries holding it, and which of them are the
/// outlines of places.
struct Around {
    /// The outlines holding the point, by the boundary each copies, with whether that
    /// boundary is a settlement's.
    outlines: Vec<(i64, bool)>,
    /// The boundaries holding the point, coarsest first. Boundaries nest, so the deeper one
    /// of two is the more specific.
    within: Vec<Boundary>,
}

impl Around {
    fn of(at: Point<f64>, probes: &Probes<'_>, source: Source) -> Self {
        let outlines: Vec<(i64, bool)> = probes
            .containing(OUTLINES, at, |_| true)
            .map(|outline| {
                let boundary = match outline.get(FEATURE) {
                    Some(ValueRef::Integer(id)) => id,
                    _ => 0,
                };
                let settled =
                    text(&outline, "place").is_some_and(|place| SETTLEMENTS.contains(&place));
                (boundary, settled)
            })
            .collect();
        let mut within: Vec<Boundary> = probes
            .containing(source.areas, at, administrative)
            .map(|area| {
                let id = source.origin.feature(&area);
                Boundary {
                    id,
                    level: level(&area),
                    name: text(&area, "name").map(str::to_owned),
                    zone: text(&area, "timezone").map(str::to_owned),
                    settled: outlines
                        .iter()
                        .any(|(boundary, settled)| *boundary == id && *settled),
                }
            })
            .collect();
        within.sort_by_key(|boundary| boundary.level);
        Self { outlines, within }
    }

    /// The municipality holding the point, as its boundary and its name.
    ///
    /// A city's own boundary first, where one holds the point: what lies inside the city is
    /// in the city, so Moscow's districts, at level 8 in the city that is a region at level
    /// 4, are not what an answer names. Then the deepest named boundary that is not finer
    /// than a municipality, since a city is divided into quarters below that level, and an
    /// answer reading "Genève, Pâquis" names a neighbourhood where the reader wanted the
    /// town. Where nothing reaches level 8 -- outside the country, or where the data stops
    /// -- the coarsest named thing that does contain the point is better than nothing.
    fn locality(&self) -> Option<(i64, &str)> {
        let titled = || {
            self.within
                .iter()
                .filter_map(|boundary| Some((boundary, boundary.name.as_deref()?)))
        };
        let municipal = |boundary: &&Boundary| boundary.level <= MUNICIPALITY;
        titled()
            .rev()
            .find(|(boundary, _)| boundary.settled && municipal(boundary))
            .or_else(|| titled().rev().find(|(boundary, _)| municipal(boundary)))
            .or_else(|| titled().next())
            .map(|(boundary, name)| (boundary.id, name))
    }
}

/// An administrative boundary around a point, as its locality is chosen from.
struct Boundary {
    id: i64,
    level: u8,
    name: Option<String>,
    zone: Option<String>,
    /// Whether it is the outline of a city, a town or a village.
    settled: bool,
}

fn administrative(area: &FeatureRef<'_>) -> bool {
    text(area, "boundary") == Some("administrative")
}

/// A feature's `admin_level`, or 0 where it states none or one that is not a level.
fn level(feature: &FeatureRef<'_>) -> u8 {
    text(feature, "admin_level")
        .and_then(|level| level.parse().ok())
        .unwrap_or(0)
}

fn text<'a>(feature: &FeatureRef<'a>, key: &str) -> Option<&'a str> {
    feature.get(key).and_then(|value| value.as_str())
}

/// The candidates of all three collections, with the ones that are the same thing collapsed.
///
/// A street is stored as the segments its topology gives it -- five thousand
/// `Hauptstrasse` in Switzerland are a hundred thousand segments -- so a candidate is not
/// an entry until the ones sharing a name, a kind and a municipality have become one. The
/// survivor is the most prominent of the group, which for a street is the segment carrying
/// the best road class, and it takes the names of all of them.
///
/// A point of interest is one thing only within [`SAME_PLACE`] of another: the shops of a
/// chain share a name and a town and are still each somewhere, and a reader clicking on the
/// map beside one of them has to be answered with that one.
///
/// Every candidate has to be seen before the first entry is known, so what is held of each
/// is what bounds the merge: what it is grouped and ordered by and where it is stored
/// ([`Held`]), which is 48 bytes and its name, where the candidate itself is a kilobyte.
/// The candidates of a group are read again when its turn comes, and its entries are
/// handed on before the next group is read.
fn merge(stored: Stored<'_>) -> Outputs<'_> {
    let inputs = CANDIDATES.map(|name| stored.input(name));
    let mut held: Vec<Held> = Vec::new();
    for (input, collection) in (0u8..).zip(inputs) {
        held.par_extend(
            collection
                .par_iter()
                .filter_map(|candidate| Held::of(&candidate, input)),
        );
    }
    // Sorted so that a group is a run, and the best member of it leads. Those the order
    // does not tell apart keep the order they were read in, which is fixed, so two runs of
    // the recipe give the same collection.
    held.par_sort_by(|a, b| a.order().cmp(&b.order()));

    let mut next = 0;
    let groups = std::iter::from_fn(move || {
        let first = held.get(next)?;
        let length = held[next..].partition_point(|other| other.group() == first.group());
        let members = held[next..next + length]
            .iter()
            .filter_map(|member| inputs[usize::from(member.input)].get(member.id))
            .map(|candidate| candidate.to_owned());
        let mut entries = collapse(first.kind == Kind::Poi, members);
        for entry in &mut entries {
            entry.tags.remove(WHERE);
        }
        next += length;
        Some(entries)
    });
    Box::new(groups.flatten())
}

/// What the merge holds of a candidate: what makes it the same thing as another, what
/// puts the best of a group first, and where the candidate is read again.
struct Held {
    /// The name a reader types, normalized.
    name: Box<str>,
    /// The boundary its locality names, or 0 for none.
    boundary: i64,
    /// Its identifier, which breaks the last tie in the merge's order.
    feature: i64,
    /// Its identifier in the collection it is read from.
    id: u64,
    kind: Kind,
    prominence: u8,
    /// Which of [`CANDIDATES`] it is read from.
    input: u8,
}

impl Held {
    /// What is held of a candidate read from an input, or `None` for one with no name.
    fn of(candidate: &FeatureRef<'_>, input: u8) -> Option<Self> {
        let integer = |key: &str| match candidate.get(key) {
            Some(ValueRef::Integer(value)) => Some(value),
            _ => None,
        };
        Some(Self {
            name: normalize(text(candidate, "name")?).into(),
            boundary: integer(WHERE).unwrap_or(0),
            feature: integer(FEATURE).unwrap_or(0),
            id: candidate.id(),
            kind: Kind::named(text(candidate, KIND).unwrap_or("other")),
            prominence: integer(PROMINENCE)
                .and_then(|prominence| u8::try_from(prominence).ok())
                .unwrap_or(u8::MAX),
            input,
        })
    }

    /// What makes two candidates the same thing: the name a reader types, what it is, and
    /// where it is. Without the locality every `Hauptstrasse` in the country would collapse
    /// into one entry; with the locality's name rather than its boundary, every
    /// `Main Street` in every town called Springfield would.
    fn group(&self) -> (&str, &'static str, i64) {
        (&self.name, self.kind.name(), self.boundary)
    }

    /// What the candidates are sorted by: group by group, the most prominent of each
    /// first.
    fn order(&self) -> ((&str, &'static str, i64), u8, i64) {
        (self.group(), self.prominence, self.feature)
    }
}

/// The candidates of one group, best first, as the entries they make: one, or for points
/// of interest one for each place they are at.
fn collapse(poi: bool, group: impl IntoIterator<Item = Feature>) -> Vec<Feature> {
    let mut entries: Vec<Feature> = Vec::new();
    for candidate in group {
        let same = entries
            .iter_mut()
            .find(|entry| !poi || apart(entry, &candidate) <= SAME_PLACE);
        match same {
            // Another segment of the same street, or the same shop mapped twice: the entry
            // keeps what it was, and takes any name this one knew it by that the entry did
            // not. Its other tags stay its own, so an address is never pieced together
            // from two features.
            Some(entry) => take_names(entry, &candidate),
            None => entries.push(candidate),
        }
    }
    entries
}

/// How far apart, in metres on the ground, two points of interest of one name in one town
/// may lie and still be one thing.
///
/// A shop is often mapped twice, as a node and as the building it is in, and a stop once
/// per platform. Measured over the Swiss import on 2026-09-29, of the points of interest
/// sharing a name and a town with another, half lie within 10 m of the nearest of them and
/// three in four within 50 m; the rest spread out to kilometres, which is where the
/// branches of a chain are.
const SAME_PLACE: f64 = 50.0;

/// The distance between two candidates' points, in metres on the ground.
///
/// Their points are in Web Mercator, which stretches a distance by one over the cosine of
/// the latitude -- half as much again in Switzerland -- so it is shrunk back at theirs.
fn apart(a: &Feature, b: &Feature) -> f64 {
    let (Geometry::Point(a), Geometry::Point(b)) = (&a.geometry, &b.geometry) else {
        return f64::INFINITY;
    };
    let [_, lat] = mercator::to_degrees(a.x(), a.y());
    (a.x() - b.x()).hypot(a.y() - b.y()) * lat.to_radians().cos()
}

/// The entry, also known by the names `absorbed` was.
///
/// A key already present is left as it was: the entry's own spelling of a name wins over
/// the one a segment it absorbed carried.
fn take_names(entry: &mut Feature, absorbed: &Feature) {
    for (key, value) in absorbed.tags.iter() {
        if classify::is_name(key) && !entry.has(key) {
            entry.tags.insert(key, value.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use geo::point;

    use super::*;

    /// A candidate as the join writes one, `east` metres on the ground east of Lausanne.
    fn candidate(name: &str, kind: Kind, east: f64, feature: i64) -> Feature {
        let [x, y] = mercator::from_degrees(6.63, 46.52);
        // A metre on the ground is this many in Web Mercator at Lausanne's latitude.
        let stretch = 1.0 / 46.52_f64.to_radians().cos();
        Feature::new(point!(x: x + east * stretch, y: y).into())
            .with("name", Value::from(name))
            .with(KIND, Value::from(kind.name()))
            .with(LOCALITY, Value::from("Lausanne"))
            .with(FEATURE, Value::Integer(feature))
    }

    fn features(entries: &[Feature]) -> Vec<i64> {
        entries
            .iter()
            .map(|entry| match entry.get(FEATURE) {
                Some(Value::Integer(id)) => *id,
                _ => 0,
            })
            .collect()
    }

    #[test]
    fn the_shops_of_a_chain_stay_where_each_of_them_is() {
        let merged = collapse(
            true,
            [
                candidate("Coop", Kind::Poi, 0.0, 1),
                candidate("Coop", Kind::Poi, 2_000.0, 2),
            ],
        );
        assert_eq!(features(&merged), [1, 2]);
    }

    #[test]
    fn a_shop_mapped_twice_is_one_entry_with_both_its_names() {
        let building = candidate("Coop", Kind::Poi, 20.0, 2)
            .with("name:de", Value::from("Coop Genossenschaft"));
        let merged = collapse(true, [candidate("Coop", Kind::Poi, 0.0, 1), building]);
        assert_eq!(features(&merged), [1]);
        assert!(merged[0].has("name:de"));
    }

    #[test]
    fn a_street_is_one_entry_however_far_its_segments_run() {
        let merged = collapse(
            false,
            [
                candidate("Avenue de Rhodanie", Kind::Street, 0.0, 1),
                candidate("Avenue de Rhodanie", Kind::Street, 2_000.0, 2),
            ],
        );
        assert_eq!(features(&merged), [1]);
    }

    #[test]
    fn an_address_is_written_as_its_country_writes_one() {
        assert_eq!(
            written("Avenue de la Gare", "12", Some("CH")),
            "Avenue de la Gare 12"
        );
        assert_eq!(
            written("Rue de la Gare", "12", Some("FR")),
            "12 Rue de la Gare"
        );
        assert_eq!(written("Main Street", "12", None), "Main Street 12");
    }

    #[test]
    fn a_feature_of_overture_is_no_element_of_openstreetmap() {
        // A way of OpenStreetMap's, as its import stores it, is itself.
        let way = (4_242 << 2) | 1;
        assert_eq!(Origin::OpenStreetMap.identifier(way), 16_969);
        // The kind in the low bits is 0 to 2 for an element, and 3 for none.
        assert_eq!(Origin::Overture.identifier(4_242) & 3, 3);
        assert_eq!(Origin::Overture.identifier(4_242) >> 2, 4_242);
    }

    #[test]
    fn a_distance_is_measured_on_the_ground() {
        let a = candidate("Coop", Kind::Poi, 0.0, 1);
        let b = candidate("Coop", Kind::Poi, 50.0, 2);
        assert!((apart(&a, &b) - 50.0).abs() < 0.5);
    }
}
