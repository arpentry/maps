//! Overture's features, tagged as OpenStreetMap tags them.
//!
//! The recipes of the basemap read tags: a road is `highway`, a wood `landuse=forest`, a
//! town `place=town`. Overture says the same things in a schema of its own, a `type`, a
//! `subtype` and a `class`, which the import keeps as it is published. The three recipes
//! here say them in tags, a collection each for the points, the lines and the areas, so that
//! every other recipe and every layer of the document reads one vocabulary whatever the map
//! is drawn from.
//!
//! - Overture's base theme (land, water, land use, infrastructure) keeps the tags of the
//!   OpenStreetMap element each feature was made from, which the import has already laid
//!   out as tags: those features pass as they are.
//! - Roads, railways, buildings, divisions, places and addresses are Overture's own, and
//!   are tagged here from their class.
//!
//! What Overture does not say is not made up: it draws no border below the county, it
//! leaves out what a railway is used for, so a yard is drawn as the main line beside it
//! (the small scales draw its railways as a network instead: `map/flavor.js`),
//! and its places come from business listings whose categories only partly meet the kinds
//! of place the map has an icon for. The others are tagged as listings, which the map does
//! not draw and the gazetteer finds by name.

use arpentry_collection::{Feature, FeatureRef, Value, ValueRef};
use arpentry_gazetteer::LISTED;
use arpentry_import::{OVERTURE_AREAS, OVERTURE_LINES, OVERTURE_POINTS};
use arpentry_pipeline::Recipes;

/// Overture's points, tagged.
pub(crate) const POINTS: &str = "tagged.points";

/// Overture's lines, tagged.
pub(crate) const LINES: &str = "tagged.lines";

/// Overture's areas, tagged.
pub(crate) const AREAS: &str = "tagged.areas";

/// The version of the three recipes, bumped whenever what one tags changes.
const VERSION: &str = "4";

/// The confidence a place needs to be drawn. Overture scores each place for whether it
/// exists, and publishes them all; below this they are mostly listings of what has closed
/// or never stood there.
const CONFIDENCE: f64 = 0.7;

/// The kinds of place the map draws, by Overture's `basic_category`, as the tag
/// OpenStreetMap gives the same kind. The categories are Overture's own words, as its
/// releases spell them (`pharmacy_and_drug_store`, `bank_or_credit_union`), and only those
/// whose tag the map has an icon for are here. Most of what is listed has none, a plumber
/// or a law firm, which is what a business listing is and what a map of streets leaves
/// out: such a place says its category under [`LISTED`], a tag no layer draws by, so it is
/// in no tile and still found by its name.
const CATEGORIES: [(&str, &str, &str); 81] = [
    ("restaurant", "amenity", "restaurant"),
    ("casual_eatery", "amenity", "fast_food"),
    ("fast_food_restaurant", "amenity", "fast_food"),
    ("food_truck_stand", "amenity", "fast_food"),
    ("food_court", "amenity", "food_court"),
    ("bar", "amenity", "bar"),
    ("lounge", "amenity", "bar"),
    ("alcoholic_beverage_venue", "amenity", "pub"),
    ("dance_club", "amenity", "nightclub"),
    ("cafe", "amenity", "cafe"),
    ("coffee_shop", "amenity", "cafe"),
    ("non_alcoholic_beverage_venue", "amenity", "cafe"),
    ("smoothie_juice_bar", "amenity", "cafe"),
    ("hotel", "tourism", "hotel"),
    ("resort", "tourism", "hotel"),
    ("inn", "tourism", "hotel"),
    ("lodging", "tourism", "hotel"),
    ("bed_and_breakfast", "tourism", "guest_house"),
    ("private_lodging", "tourism", "apartment"),
    ("campground", "tourism", "camp_site"),
    ("food_and_beverage_store", "shop", "convenience"),
    ("convenience_store", "shop", "convenience"),
    ("superstore", "shop", "supermarket"),
    ("warehouse_club_store", "shop", "supermarket"),
    ("discount_store", "shop", "variety_store"),
    ("department_store", "shop", "department_store"),
    ("farmers_market", "amenity", "marketplace"),
    ("pharmacy_and_drug_store", "amenity", "pharmacy"),
    ("fashion_and_apparel_store", "shop", "clothes"),
    ("hardware_home_and_garden_store", "shop", "doityourself"),
    ("sporting_goods_store", "shop", "sports"),
    ("flowers_and_gifts_store", "shop", "florist"),
    ("books_music_and_video_store", "shop", "books"),
    ("electronics_store", "shop", "electronics"),
    ("toys_and_games_store", "shop", "toys"),
    ("animal_and_pet_store", "shop", "pet"),
    ("personal_care_and_beauty_store", "shop", "cosmetics"),
    ("second_hand_store", "shop", "second_hand"),
    ("office_supply_store", "shop", "stationery"),
    (
        "musical_instrument_and_pro_audio_store",
        "shop",
        "musical_instrument",
    ),
    ("vehicle_parts_store", "shop", "car_parts"),
    ("auto_dealer", "shop", "car"),
    ("laundry_service", "shop", "laundry"),
    ("bank_or_credit_union", "amenity", "bank"),
    ("atm", "amenity", "atm"),
    ("dental_clinic", "amenity", "dentist"),
    ("hospital", "amenity", "hospital"),
    ("specialty_hospital", "amenity", "hospital"),
    ("emergency_department", "amenity", "hospital"),
    ("primary_care_or_general_clinic", "amenity", "doctors"),
    ("pediatric_clinic", "amenity", "doctors"),
    ("urgent_care_clinic", "amenity", "clinic"),
    ("outpatient_care_facility", "amenity", "clinic"),
    ("vision_or_eye_care_clinic", "shop", "optician"),
    ("library", "amenity", "library"),
    ("museum", "tourism", "museum"),
    ("art_gallery", "tourism", "gallery"),
    ("castle", "historic", "castle"),
    ("movie_theater", "amenity", "cinema"),
    ("theatre_venue", "amenity", "theatre"),
    ("performing_arts_venue", "amenity", "theatre"),
    ("casino", "amenity", "casino"),
    ("community_center", "amenity", "community_centre"),
    ("christian_place_of_worship", "amenity", "place_of_worship"),
    ("muslim_place_of_worship", "amenity", "place_of_worship"),
    ("jewish_place_of_worship", "amenity", "place_of_worship"),
    ("hindu_place_of_worship", "amenity", "place_of_worship"),
    ("buddhist_place_of_worship", "amenity", "place_of_worship"),
    ("gas_station", "amenity", "fuel"),
    ("fueling_station", "amenity", "fuel"),
    ("ev_charging_station", "amenity", "charging_station"),
    ("parking_garage", "amenity", "parking"),
    ("parking_lot", "amenity", "parking"),
    ("taxi_or_ride_share_service", "amenity", "taxi"),
    ("courthouse", "amenity", "courthouse"),
    ("police_station", "amenity", "police"),
    ("fire_station", "amenity", "fire_station"),
    ("gym", "leisure", "fitness_centre"),
    ("fitness_studio", "leisure", "fitness_centre"),
    ("golf_course", "leisure", "golf_course"),
    ("playground", "leisure", "playground"),
];

/// Adds the recipes of [`POINTS`], [`LINES`] and [`AREAS`].
pub(crate) fn add(recipes: &mut Recipes) {
    recipes.map(POINTS, OVERTURE_POINTS, VERSION, point);
    recipes.map(LINES, OVERTURE_LINES, VERSION, line);
    recipes.map(AREAS, OVERTURE_AREAS, VERSION, area);
}

fn point(f: &FeatureRef<'_>) -> Option<Feature> {
    match text(f, "type")? {
        "division" => {
            let place = match text(f, "subtype")? {
                "country" => "country",
                "region" => "state",
                // A locality says what it is, a city or a hamlet; one that does not is
                // drawn as the least of them that has a name on the map.
                "locality" => text(f, "class").unwrap_or("village"),
                "borough" => "borough",
                "macrohood" => "suburb",
                "neighborhood" => "neighbourhood",
                // The least of the divisions is a square or a housing estate more often
                // than a quarter, and Overture does not say which: named as a square is,
                // once the map shows its streets.
                "microhood" => "square",
                // A municipality is an outline, which OpenStreetMap names where its
                // town stands: the locality, here. A county is an outline too, drawn as a
                // border: OpenStreetMap names few of them at a point, and Overture all of
                // them, where the outline's centre falls, "Lausanne" the district beside
                // Lausanne the city.
                _ => return None,
            };
            // The seat of a country or of a region of one. Overture also records the
            // seat of every municipality, which OpenStreetMap does not call a capital.
            let capital = match text(f, "capital_of") {
                Some("country" | "dependency") => Some("yes"),
                Some("macroregion" | "region") => Some("4"),
                _ => None,
            };
            // Overture's own `admin_level` counts the steps down from the country; a
            // country and a region take OpenStreetMap's, as their outlines do, and the
            // settlements, which have none there, lose it.
            let level = match place {
                "country" => Some("2"),
                "state" => Some("4"),
                _ => None,
            };
            Some(
                f.to_owned()
                    .with("place", Value::from(place))
                    .with("capital", capital.map(Value::from))
                    .with("admin_level", level.map(Value::from)),
            )
        }
        "place" => {
            let confident = f
                .get("confidence")
                .and_then(|confidence| confidence.as_f64())
                .is_some_and(|confidence| confidence >= CONFIDENCE);
            // Open unless it says it has closed: the listings of some of Overture's sources
            // say nothing of it, two in five of the confident ones around Lausanne in the
            // release of 2026-11-18, every Foursquare one among them.
            let closed = text(f, "operating_status").is_some_and(|status| status != "open");
            if !confident || closed {
                return None;
            }
            // A listing that says no category is still a place of its name.
            let category = text(f, "basic_category").unwrap_or("place");
            let (key, value) = CATEGORIES
                .iter()
                .find(|(basic, ..)| *basic == category)
                .map_or((LISTED, category), |(_, key, value)| (*key, *value));
            // Its address as OpenStreetMap tags one: the street and number on one line, as
            // Overture writes them and the card shows them, the post code and the town.
            Some(
                f.to_owned()
                    .with(key, Value::from(value))
                    .with("addr:street", f.get("freeform").map(Value::from))
                    .with("addr:postcode", f.get("postcode").map(Value::from))
                    .with("addr:city", f.get("locality").map(Value::from)),
            )
        }
        // An address is a number on a street, which is what the buildings are numbered by,
        // in a country, which is what says how the two are written together.
        "address" => Some(
            f.to_owned()
                .with("addr:housenumber", f.get("number").map(Value::from))
                .with("addr:street", f.get("street").map(Value::from))
                .with("addr:country", f.get("country").map(Value::from)),
        ),
        kind => base(kind).then(|| f.to_owned()),
    }
}

fn line(f: &FeatureRef<'_>) -> Option<Feature> {
    match text(f, "type")? {
        "segment" => {
            let class = text(f, "class");
            let feature = match text(f, "subtype")? {
                "road" => {
                    let highway = match class {
                        None | Some("unknown") => "road".to_owned(),
                        Some(class) if f.has("is_link") && LINKED.contains(&class) => {
                            format!("{class}_link")
                        }
                        Some(class) => class.to_owned(),
                    };
                    let subclass = text(f, "subclass");
                    let service = subclass.filter(|kind| SERVICES.contains(kind));
                    let footway = match subclass {
                        Some("sidewalk") => Some("sidewalk"),
                        Some("crosswalk") => Some("crossing"),
                        _ => None,
                    };
                    // The heading no one may take, which is the other one of a way drawn
                    // from its start to its end.
                    let oneway = match text(f, "denied_heading") {
                        Some("backward") => Some("yes"),
                        Some("forward") => Some("-1"),
                        _ => None,
                    };
                    let access = text(f, "access_restriction").and_then(|restriction| {
                        let (_, access) = ACCESS.iter().find(|(said, _)| *said == restriction)?;
                        Some(*access)
                    });
                    f.to_owned()
                        .with("highway", Value::from(highway))
                        .with("service", service.map(Value::from))
                        .with("footway", footway.map(Value::from))
                        .with("oneway", oneway.map(Value::from))
                        .with("access", access.map(Value::from))
                        .with("surface", f.get("road_surface").map(Value::from))
                }
                "rail" => {
                    // A track no train runs on is that before it is a gauge, and the gauge
                    // of a railway is not a kind of railway to the map.
                    let railway = match class {
                        _ if f.has("is_abandoned") => "abandoned",
                        _ if f.has("is_disused") => "disused",
                        None | Some("standard_gauge" | "narrow_gauge" | "unknown") => "rail",
                        Some(class) => class,
                    };
                    f.to_owned().with("railway", Value::from(railway))
                }
                "water" => f.to_owned().with("route", Value::from("ferry")),
                _ => return None,
            };
            let yes = |flag: &str| f.has(flag).then(|| Value::from("yes"));
            Some(
                feature
                    .with("bridge", yes("is_bridge"))
                    .with("tunnel", yes("is_tunnel"))
                    .with("layer", f.get("level").map(Value::from)),
            )
        }
        "division_boundary" => border(f),
        // The base theme draws a bridge as the way that crosses it, with that way's tags,
        // and the road or the railway on it is a segment already: left a road, it would be
        // drawn twice, and as a bridge from end to end.
        "infrastructure" if text(f, "subtype") == Some("bridge") => Some(
            f.to_owned()
                .with("highway", None::<Value>)
                .with("railway", None::<Value>),
        ),
        kind => base(kind).then(|| f.to_owned()),
    }
}

fn area(f: &FeatureRef<'_>) -> Option<Feature> {
    match text(f, "type")? {
        kind @ ("building" | "building_part") => {
            let (key, value) = match kind {
                "building" => ("building", text(f, "class").unwrap_or("yes")),
                _ => ("building:part", "yes"),
            };
            // Under the ground is a layer below it, which is what the buildings ask.
            let underground = f.get("is_underground") == Some(ValueRef::Bool(true));
            Some(
                f.to_owned()
                    .with(key, Value::from(value))
                    .with("building:levels", f.get("num_floors").map(Value::from))
                    .with("roof:shape", f.get("roof_shape").map(Value::from))
                    .with("layer", underground.then(|| Value::from("-1"))),
            )
        }
        "division_area" => border(f),
        kind => base(kind).then(|| f.to_owned()),
    }
}

/// The classes of road whose slip roads are a class of their own in OpenStreetMap.
const LINKED: [&str; 5] = ["motorway", "trunk", "primary", "secondary", "tertiary"];

/// Whom a road is restricted to, in Overture's words, as the `access` OpenStreetMap gives
/// such a road.
const ACCESS: [(&str, &str); 8] = [
    ("denied", "no"),
    ("as_private", "private"),
    ("as_permitted", "permissive"),
    ("at_destination", "destination"),
    ("as_customer", "customers"),
    ("to_deliver", "delivery"),
    ("to_farm", "agricultural"),
    ("for_forestry", "forestry"),
];

/// The subclasses of a service road OpenStreetMap tags as `service`.
const SERVICES: [&str; 3] = ["driveway", "parking_aisle", "alley"];

/// Whether a type is of Overture's base theme, whose features carry the tags of the
/// OpenStreetMap element they were made from and are drawn by them.
fn base(kind: &str) -> bool {
    matches!(kind, "land" | "water" | "land_use" | "infrastructure")
}

/// A border, or the outline of a division, on land and undisputed, at the `admin_level`
/// OpenStreetMap gives a division of its kind.
///
/// Overture's own `admin_level` counts the steps down from the country, which is another
/// scale: a Swiss canton is 1 there and 4 in OpenStreetMap.
fn border(f: &FeatureRef<'_>) -> Option<Feature> {
    // A border two countries dispute is not drawn, as the way OpenStreetMap tags
    // `boundary=disputed` is not: drawn as a border, it would settle what the map takes
    // no side in.
    let is = |flag: &str, value: bool| f.get(flag) == Some(ValueRef::Bool(value));
    if is("is_land", false) || is("is_disputed", true) {
        return None;
    }
    let level = match text(f, "subtype")? {
        "country" | "dependency" => "2",
        "macroregion" => "3",
        "region" => "4",
        "macrocounty" => "5",
        "county" => "6",
        "localadmin" | "locality" => "8",
        _ => return None,
    };
    Some(
        f.to_owned()
            .with("boundary", Value::from("administrative"))
            .with("admin_level", Value::from(level)),
    )
}

fn text<'a>(feature: &FeatureRef<'a>, key: &str) -> Option<&'a str> {
    feature.get(key).and_then(|value| value.as_str())
}
