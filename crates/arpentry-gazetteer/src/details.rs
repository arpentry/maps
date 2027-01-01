//! What a reader reads about an entry, read out of the tags OpenStreetMap gives it.
//!
//! [`arpentry_search::Details`] says what a detail *is*; this module knows how mappers
//! *write* it, which is the half that belongs to the source. A value is read leniently
//! -- `designated` is a wheelchair's `yes`, a website without its scheme is still one, the
//! hours come in a dozen spellings -- and dropped when it does not read, so an entry never
//! carries a value a page would have to second-guess.

use arpentry_collection::FeatureRef;
use arpentry_search::{Access, Address, Article, Category, Details, Identifiers, Reservation};

use crate::ZONE;

/// The tags an entry's details are read from.
///
/// An admission rather than a denial, unlike the names, because every one is carried
/// through the `places` collection and read into the shard a query reads first, and a
/// tag earns its bytes only if a reader reads it. The list is what named Swiss points of
/// interest carry most, measured over `osm.points` and `osm.areas` on 2026-09-28 and
/// 2026-09-30: the operator, the website, the opening hours and the phone on a third to a
/// fifth of them, and the identifiers other datasets know them by on one in twenty. A
/// restaurant's terrace, reservations and menu are rarer -- the terrace on a fifth of Swiss
/// restaurants, the other two on fewer than one in a hundred, as Geofabrik's taginfo counted
/// on 2026-10-14 -- and are read for what a reader choosing where to eat asks first, and for
/// a check of a place against its own website to add. Left out are the notes --
/// `description`, `note`, `image` run to a hundred bytes each -- and what is for mappers,
/// like `check_date` and `source`.
const READ: [&str; 40] = [
    "amenity",
    "shop",
    "tourism",
    "healthcare",
    "office",
    "craft",
    "leisure",
    "historic",
    "cuisine",
    "sport",
    "religion",
    "brand",
    "operator",
    "addr:street",
    "addr:housenumber",
    "addr:postcode",
    "addr:city",
    "opening_hours",
    "phone",
    "contact:phone",
    "contact:mobile",
    "email",
    "contact:email",
    "website",
    "contact:website",
    "url",
    "wheelchair",
    "outdoor_seating",
    "reservation",
    "website:menu",
    "ele",
    "wikidata",
    "wikipedia",
    "wikimedia_commons",
    "brand:wikidata",
    "operator:wikidata",
    "network:wikidata",
    "name:etymology:wikidata",
    "uic_ref",
    ZONE,
];

/// Whether a tag is one an entry's details are read from; see [`READ`].
pub(crate) fn is_read(key: &str) -> bool {
    READ.contains(&key)
}

/// The keys that say what a point of interest is, most telling first: a thing tagged both
/// `amenity=restaurant` and `tourism=attraction` is a restaurant.
const CLASSES: [&str; 8] = [
    "amenity",
    "shop",
    "tourism",
    "healthcare",
    "office",
    "craft",
    "leisure",
    "historic",
];

/// The keys that say what sort of one it is, for whichever class it has.
const SPECIALTIES: [&str; 3] = ["cuisine", "sport", "religion"];

/// Everything a reader reads about a feature, from its tags.
pub(crate) fn details(feature: &FeatureRef<'_>) -> Details {
    let text = |key: &str| {
        feature
            .get(key)
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let first = |keys: &[&str]| keys.iter().find_map(|key| text(key));

    let category = CLASSES.iter().find_map(|key| {
        let listed = values(text(key)?);
        // `shop=yes` says there is a shop and not which.
        let known = listed
            .iter()
            .any(|value| !matches!(value.as_str(), "yes" | "no"));
        known.then(|| Category {
            key: (*key).to_owned(),
            values: listed,
            specialties: first(&SPECIALTIES).map(values).unwrap_or_default(),
        })
    });

    let address = Address {
        street: text("addr:street").map(str::to_owned),
        housenumber: text("addr:housenumber").map(str::to_owned),
        postcode: text("addr:postcode").map(str::to_owned),
        city: text("addr:city").map(str::to_owned),
    };

    let mut phones: Vec<String> = Vec::new();
    for value in ["phone", "contact:phone", "contact:mobile"]
        .iter()
        .filter_map(|key| text(key))
    {
        for phone in split_phones(value) {
            // The same number spelled twice, as `phone` and as `contact:phone`.
            let digits = |phone: &str| {
                phone
                    .chars()
                    .filter(char::is_ascii_digit)
                    .collect::<String>()
            };
            if !phones.iter().any(|kept| digits(kept) == digits(&phone)) {
                phones.push(phone);
            }
        }
    }

    Details {
        category,
        address: (address != Address::default()).then_some(address),
        hours: text("opening_hours").and_then(|value| crate::hours::hours(value, text(ZONE))),
        phones,
        website: ["website", "contact:website", "url"]
            .iter()
            .filter_map(|key| text(key))
            .find_map(website),
        email: ["email", "contact:email"]
            .iter()
            .filter_map(|key| text(key))
            .flat_map(values)
            .find(|value| is_email(value)),
        brand: text("brand").map(str::to_owned),
        operator: text("operator").map(str::to_owned),
        wheelchair: text("wheelchair").and_then(access),
        menu: text("website:menu").and_then(website),
        reservation: text("reservation").and_then(reservation),
        outdoor_seating: text("outdoor_seating").and_then(outside),
        elevation: crate::classify::number(feature, "ele")
            // Lower than the Dead Sea or higher than Everest is a typo, not a height.
            .filter(|metres| (-500.0..9_000.0).contains(metres))
            .map(|metres| {
                #[expect(clippy::cast_possible_truncation, reason = "within the range above")]
                let metres = metres.round() as i32;
                metres
            }),
        identifiers: Identifiers {
            wikidata: text("wikidata").and_then(item),
            wikipedia: text("wikipedia").and_then(article),
            commons: text("wikimedia_commons").and_then(commons),
            brand: text("brand:wikidata").map(items).unwrap_or_default(),
            operator: text("operator:wikidata").map(items).unwrap_or_default(),
            network: text("network:wikidata").map(items).unwrap_or_default(),
            etymology: text("name:etymology:wikidata")
                .map(items)
                .unwrap_or_default(),
            uic: text("uic_ref").and_then(|value| value.parse().ok()),
        },
    }
}

/// The values of a tag that holds several, which OpenStreetMap separates with `;`.
fn values(value: &str) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The numbers a phone tag holds. Mappers separate them with `;` as the wiki says, and
/// now and then with `,` or `/`, which a number never holds before its next `+` or `0`.
fn split_phones(value: &str) -> Vec<String> {
    let mut phones = Vec::new();
    for part in value.split(';') {
        let mut rest = part;
        while let Some(at) = rest
            .char_indices()
            .skip(1)
            .find(|&(at, c)| {
                matches!(c, ',' | '/') && rest[at + 1..].trim_start().starts_with(['+', '0'])
            })
            .map(|(at, _)| at)
        {
            phones.push(&rest[..at]);
            rest = &rest[at + 1..];
        }
        phones.push(rest);
    }
    phones
        .into_iter()
        .map(str::trim)
        .filter(|phone| is_phone(phone))
        .map(str::to_owned)
        .collect()
}

/// Whether text is a telephone number: digits, the separators people write between them,
/// and a `+` in front, with enough digits to dial. `144` is a number; `tbd` is not.
fn is_phone(text: &str) -> bool {
    let digits = text.chars().filter(char::is_ascii_digit).count();
    (3..=17).contains(&digits)
        && text
            .chars()
            .enumerate()
            .all(|(at, c)| c.is_ascii_digit() || " ()./-".contains(c) || (at == 0 && c == '+'))
}

/// A website as a link, or `None` for text that is not one.
///
/// Mappers often leave out the scheme, so a bare host is taken as `https`; a scheme other
/// than the web's is refused rather than linked, since `javascript:` is text too.
fn website(value: &str) -> Option<String> {
    let first = value.split(';').next()?.trim();
    let (scheme, rest) = match first.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("https".to_owned(), first),
    };
    if !matches!(scheme.as_str(), "http" | "https") {
        return None;
    }
    let host = rest.split(['/', '?', '#']).next()?;
    let host_is_one = host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | ':'));
    (host_is_one && !rest.chars().any(char::is_whitespace)).then(|| format!("{scheme}://{rest}"))
}

/// Whether text is an email address: something, an `@`, and a host with a dot in it.
fn is_email(text: &str) -> bool {
    let Some((local, host)) = text.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && !text.chars().any(|c| c.is_whitespace() || c == ',')
        && !host.contains('@')
}

/// What `wheelchair=*` says, or `None` for a value that says something else --
/// `no;limited`, or a sentence.
fn access(value: &str) -> Option<Access> {
    match value {
        "yes" | "designated" => Some(Access::Yes),
        "limited" => Some(Access::Limited),
        "no" => Some(Access::No),
        _ => None,
    }
}

/// What `reservation=*` says, or `None` for a value that says something else --
/// `members_only`, a list.
fn reservation(value: &str) -> Option<Reservation> {
    match value {
        "yes" => Some(Reservation::Yes),
        "recommended" => Some(Reservation::Recommended),
        "required" => Some(Reservation::Required),
        "no" => Some(Reservation::No),
        _ => None,
    }
}

/// What `outdoor_seating=*` says: `no` none, `yes` some, and the kinds mappers name in its
/// place -- a terrace, a garden -- some too.
fn outside(value: &str) -> Option<bool> {
    match value {
        "no" => Some(false),
        "yes" | "terrace" | "garden" | "veranda" | "patio" | "sidewalk" | "pedestrian_zone"
        | "street" | "parklet" | "roof" | "balcony" => Some(true),
        _ => None,
    }
}

/// A Wikidata item's number, from `Q72`; the first of several. For the item a feature
/// *is*, which is one thing whatever a mapper listed.
pub(crate) fn item(value: &str) -> Option<u64> {
    items(value).into_iter().next()
}

/// Every Wikidata item a tag names, from `Q72;Q11943`, as numbers, each once: a street
/// named after two people, a stop on two networks. What does not read as an item is left
/// out.
fn items(value: &str) -> Vec<u64> {
    let mut numbers: Vec<u64> = Vec::new();
    for number in value.split(';').filter_map(|part| {
        part.trim()
            .strip_prefix(['Q', 'q'])?
            .parse()
            .ok()
            .filter(|&number| number > 0)
    }) {
        if !numbers.contains(&number) {
            numbers.push(number);
        }
    }
    numbers
}

/// A Wikipedia article, from `de:Matterhorn` as the wiki says to write it, or from the
/// article's address, which mappers paste as often and which escapes what is not ASCII.
fn article(value: &str) -> Option<Article> {
    let (language, title) = match value.split_once(".wikipedia.org/wiki/") {
        Some((before, title)) => (before.rsplit('/').next()?, title),
        None => value.split_once(':')?,
    };
    let language = language.trim();
    let title = percent_encoding::percent_decode_str(title.trim())
        .decode_utf8()
        .ok()?
        .replace('_', " ");
    let is_language = (2..=12).contains(&language.len())
        && language.starts_with(|c: char| c.is_ascii_lowercase())
        && language.chars().all(|c| c.is_ascii_lowercase() || c == '-');
    (is_language && !title.is_empty()).then(|| Article {
        language: language.to_owned(),
        title,
    })
}

/// A page on Wikimedia Commons, which names its namespace: `Category:Matterhorn`,
/// `File:Matterhorn.jpg`. A bare title could be either, so it is not a page.
fn commons(value: &str) -> Option<String> {
    let (namespace, title) = value.split_once(':')?;
    (matches!(namespace, "Category" | "File") && !title.trim().is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use arpentry_collection::{Collection, CollectionWriter, Feature, Value};
    use arpentry_search::Hours;
    use geo::point;

    use super::*;

    fn with<T>(tags: &[(&str, &str)], f: impl Fn(&FeatureRef<'_>) -> T) -> T {
        let directory = tempfile::tempdir().expect("a directory");
        let mut writer = CollectionWriter::create(&directory.path().join("one")).expect("a writer");
        let feature = tags.iter().fold(
            Feature::new(point!(x: 0.0, y: 0.0).into()),
            |feature, (key, value)| feature.with(key, Value::from(*value)),
        );
        writer.add(1, &feature).expect("added");
        let collection: Collection = writer.finish(None).expect("finished");
        let feature = collection.iter().next().expect("the one feature");
        f(&feature)
    }

    #[test]
    fn a_restaurant_reads_as_what_it_is_and_how_to_reach_it() {
        let read = with(
            &[
                ("amenity", "restaurant"),
                ("tourism", "attraction"),
                ("cuisine", "pizza;italian"),
                ("addr:street", "Rue de Bourg"),
                ("addr:housenumber", "10"),
                ("opening_hours", "Mo-Sa 11:00-23:00"),
                (ZONE, "Europe/Zurich"),
                ("phone", "+41 21 312 00 00"),
                ("contact:phone", "+41213120000; +41 79 000 00 00"),
                ("website", "dieci.ch/lausanne"),
                ("email", "not an address; info@dieci.ch"),
                ("wheelchair", "designated"),
                ("outdoor_seating", "terrace"),
                ("reservation", "recommended"),
                ("website:menu", "dieci.ch/lausanne/carte"),
                ("wikidata", "Q42"),
                ("brand:wikidata", "Q7"),
            ],
            details,
        );
        let category = read.category.expect("a category");
        assert_eq!(category.key, "amenity");
        assert_eq!(category.values, ["restaurant"]);
        assert_eq!(category.specialties, ["pizza", "italian"]);
        let address = read.address.expect("an address");
        assert_eq!(address.street.as_deref(), Some("Rue de Bourg"));
        assert_eq!(address.city, None);
        let Some(Hours::Schedule(schedule)) = read.hours else {
            panic!("a schedule");
        };
        assert_eq!(schedule.zone.as_deref(), Some("Europe/Zurich"));
        // The same number under two keys is one number.
        assert_eq!(read.phones, ["+41 21 312 00 00", "+41 79 000 00 00"]);
        assert_eq!(read.website.as_deref(), Some("https://dieci.ch/lausanne"));
        assert_eq!(read.email.as_deref(), Some("info@dieci.ch"));
        assert_eq!(read.wheelchair, Some(Access::Yes));
        // A terrace is seats outside, whatever kind a mapper named.
        assert_eq!(read.outdoor_seating, Some(true));
        assert_eq!(read.reservation, Some(Reservation::Recommended));
        assert_eq!(
            read.menu.as_deref(),
            Some("https://dieci.ch/lausanne/carte")
        );
        assert_eq!(read.identifiers.wikidata, Some(42));
        assert_eq!(read.identifiers.brand, [7]);
    }

    #[test]
    fn a_value_that_does_not_read_is_left_out() {
        let read = with(
            &[
                ("shop", "yes"),
                ("website", "javascript:alert(1)"),
                ("email", "info at dieci.ch"),
                ("phone", "tbd"),
                ("wheelchair", "no;limited"),
                ("outdoor_seating", "maybe"),
                ("reservation", "members_only"),
                ("website:menu", "ask the waiter"),
                ("ele", "12000"),
                ("wikidata", "Matterhorn"),
                ("wikipedia", "Matterhorn"),
                ("wikimedia_commons", "Matterhorn.jpg"),
                ("uic_ref", "85 03000"),
            ],
            details,
        );
        assert_eq!(read, Details::default());
    }

    #[test]
    fn identifiers_read_as_their_datasets_write_them() {
        let read = with(
            &[
                (
                    "wikipedia",
                    "https://fr.wikipedia.org/wiki/Cath%C3%A9drale_de_Lausanne",
                ),
                ("wikimedia_commons", "Category:Lausanne Cathedral"),
                ("uic_ref", "8501120"),
                ("ele", "4478,2 m"),
            ],
            details,
        );
        let article = read.identifiers.wikipedia.expect("an article");
        assert_eq!(article.language, "fr");
        assert_eq!(article.title, "Cathédrale de Lausanne");
        assert_eq!(
            read.identifiers.commons.as_deref(),
            Some("Category:Lausanne Cathedral")
        );
        assert_eq!(read.identifiers.uic, Some(8_501_120));
        assert_eq!(read.elevation, Some(4478));
        let written = with(&[("wikipedia", "de:Matterhorn")], details);
        assert_eq!(
            written.identifiers.wikipedia,
            Some(Article {
                language: "de".to_owned(),
                title: "Matterhorn".to_owned()
            })
        );
    }

    #[test]
    fn phones_separated_by_anything_but_a_semicolon_are_still_two() {
        assert_eq!(
            split_phones("+41 71 888 40 85, +41 71 855 21 62"),
            ["+41 71 888 40 85", "+41 71 855 21 62"]
        );
        assert_eq!(
            split_phones("044 123 45 67 / 079 123 45 67"),
            ["044 123 45 67", "079 123 45 67"]
        );
        // A slash inside a number is part of it.
        assert_eq!(split_phones("+41 44/123 45 67"), ["+41 44/123 45 67"]);
    }

    #[test]
    fn every_item_a_tag_lists_is_kept_once_and_the_feature_is_one() {
        let read = with(
            &[
                ("highway", "residential"),
                ("wikidata", "Q1;Q2"),
                ("name:etymology:wikidata", "Q123; Q456;Q123;not an item"),
                ("network:wikidata", "q9"),
            ],
            details,
        );
        let ids = read.identifiers;
        assert_eq!(ids.wikidata, Some(1));
        assert_eq!(ids.etymology, [123, 456]);
        assert_eq!(ids.network, [9]);
        assert!(ids.brand.is_empty());
    }
}
