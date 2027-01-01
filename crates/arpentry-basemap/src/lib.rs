//! The recipes of a general-purpose basemap, in two flavors: one drawn from OpenStreetMap
//! and one from what Overture Maps publishes (see [`Flavor`]). The flavors share every
//! recipe below that reads points, lines and areas, and differ in where those come from:
//! the import of OpenStreetMap, or Overture's features tagged as OpenStreetMap tags them
//! (`overture.rs`).
//!
//! They produce the collections the basemap's document reads beyond what the import writes.
//! Everything else the map needs -- filters, chains, zoom ranges -- is in the document,
//! written as JavaScript modules in `map/` and evaluated from `map/map.js`.
//!
//! - **Subjects**: `landuse`, `leisure`, `natural` and `amenity`, the areas carrying the
//!   key, less the ways already covered by a multipolygon carrying it, which would draw one
//!   area twice.
//! - **Points**: `point.node` and `point.area`, places and points of interest, the second
//!   placed on the surface of the areas that are places rather than stretches of ground. A
//!   place's rank, or for a country or a division of one the room its outline gives its
//!   name, becomes its zoom range, so one collection serves every zoom and the index skips
//!   what is not drawn yet. The cities are in `point.city`, apart from the rest: each is
//!   named from the zoom the piece of the screen it lies in has room for its name, which
//!   only its neighbours can say (see [`cities`]).
//! - **Buildings**: `building`, each with the zone it stands in, looked up once instead of
//!   on every tile, and its height, which an outline modelled in parts leaves to them.
//!   `building.part` holds the parts, for the outline each stands within to find.
//! - **Ocean**: `ocean` and `ocean.simplified`, the sea as one tag over the water polygons
//!   of <https://osmdata.openstreetmap.de/>, which are imported apart from OpenStreetMap
//!   into [`WATER_POLYGONS`] and [`SIMPLIFIED_WATER_POLYGONS`]: the import does not
//!   assemble the coastline, a continent's worth of rings, and that site does. The
//!   simplified polygons are drawn at the small scales, so `ocean.simplified` holds them as a
//!   level per zoom, each simplified to a pixel at its zoom and cut into pieces a few tiles
//!   across.
//! - **Ice**: `icesheet`, the ice of Antarctica, which OpenStreetMap leaves unmapped, from the
//!   same site, imported into [`ICESHEET_POLYGONS`], and below zoom 10 a level per zoom, the
//!   pieces united and simplified (`icesheet.rs`).
//! - **Land cover**, in the Overture flavor: `landcover` and `landcover.detail`, the ground
//!   as a satellite saw it, from the two bands of Overture's `land_cover`, the one it makes
//!   for the small scales and the one for the large, imported with its other types.
//! - **Canopy**, in the Overture flavor: `canopy`, the ground under the trees, wherever they
//!   stand, traced from a canopy height map imported into [`CANOPY_HEIGHT`].
//! - **Borders**: `boundary`, every way that is a stretch of an administrative boundary,
//!   once, at the lowest level it borders at, less the borders at sea.
//!
//! ```sh
//! arpentry-basemap import switzerland.osm.pbf data
//! arpentry-basemap import water-polygons-split-3857/water_polygons.shp data
//! arpentry-basemap import simplified-water-polygons-split-3857/simplified_water_polygons.shp data
//! arpentry-basemap import antarctica-icesheet-polygons-3857/icesheet_polygons.shp data
//! arpentry-basemap derive map/map.js data
//! arpentry-basemap serve map/map.js data
//! ```
//!
//! And the Overture flavor, from the files `scripts/overture/fetch.sh` reads of a release,
//! with the water polygons and the ice sheet as above:
//!
//! ```sh
//! export ARPENTRY_FLAVOR=overture
//! arpentry-basemap import overture data --overture
//! arpentry-basemap import canopy data --name canopy_height --at-least 3
//! arpentry-basemap derive map/map.js data
//! arpentry-basemap serve map/map.js data
//! ```

// OpenStreetMap is a name, not an item to put in backticks.
#![allow(clippy::doc_markdown)]

mod icesheet;

use arpentry_collection::{Feature, FeatureRef, Value, ValueRef, Zooms};
use arpentry_generalize::{area, label_point};
use arpentry_import::BOUNDARY_LEVEL;
use arpentry_pipeline::tile::pixel;
use arpentry_pipeline::{Probes, Recipes};
use geo::line_measures::{Euclidean, Length};
use geo::{Contains, Geometry, Point};

mod ocean;

mod cities;

mod overture;

/// The version of every recipe here but the points', bumped whenever what one computes
/// changes.
const VERSION: &str = "3";

/// The version of the point recipes, bumped whenever what a place is worth or the zoom it is
/// named from changes. Apart from [`VERSION`] because the points are retuned more often than
/// the rest, and re-deriving them is cheap where re-deriving the buildings is not.
const POINT_VERSION: &str = "4";

/// The keys an area subject is made of.
const SUBJECTS: [&str; 4] = ["landuse", "leisure", "natural", "amenity"];

/// The keys a line subject is made of: the lines a chain is built from. A chain is named
/// after the collection it reads, so each needs a collection of its own.
const LINE_SUBJECTS: [&str; 4] = ["highway", "railway", "waterway", "route"];

/// The collection of the administrative borders, each carrying the `admin_level` it is
/// drawn at and nothing else.
const BORDERS: &str = "boundary";

/// The collection the water polygons are imported into: the shapefile of that name from
/// <https://osmdata.openstreetmap.de/data/water-polygons.html>, the ocean split into a grid
/// with slight overlap, in Web Mercator.
pub const WATER_POLYGONS: &str = "water_polygons";

/// The collection the simplified water polygons are imported into: the same ocean, thinned
/// for the low zooms, from the shapefile of that name beside the other.
pub const SIMPLIFIED_WATER_POLYGONS: &str = "simplified_water_polygons";

/// The collection the Antarctic ice sheet is imported into: the shapefile of that name from
/// <https://osmdata.openstreetmap.de/data/icesheet-polygons.html>, in Web Mercator and split
/// into a grid. South of 60°S OpenStreetMap takes the land to be ice unless it is mapped as
/// something else, and that site cuts what is mapped out of the land.
pub const ICESHEET_POLYGONS: &str = "icesheet_polygons";

/// The deepest zoom of the band of Overture's land cover made for the small scales. Overture
/// publishes its land cover, drawn from ESA's WorldCover, in two bands of detail, each made
/// for a range of zooms (`cartography`): 26,293 polygons for zooms 0 to 7 and 123 million
/// for zooms 8 to 15 in release 2026-10-21.0. The map draws each over the zooms it was made
/// for (`map/layers/landcover`).
const LAND_COVER_MAX_ZOOM: i64 = 7;

/// The collection the canopy is imported into: the ground where Meta and WRI's canopy height
/// map, read from the directory `scripts/canopy.sh` fetches its files into, stands 3 m high
/// and more, which leaves out the hedges, the vines and the maize a lower height takes in.
pub const CANOPY_HEIGHT: &str = "canopy_height";

/// The keys that make an area a place a point is drawn for: what a stranger navigates by,
/// and commonly mapped as the outline of a building rather than as a node.
const PLACES: [&str; 6] = [
    "amenity",
    "shop",
    "tourism",
    "office",
    "historic",
    "emergency",
];

/// What a basemap is drawn from. The two are apart on purpose: each is one source read
/// whole, for the readers who want that source, and neither borrows from the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Flavor {
    /// OpenStreetMap, and nothing else on the land: what is drawn is what is mapped there.
    #[default]
    OpenStreetMap,
    /// What Overture Maps publishes, which is OpenStreetMap's roads and ground with
    /// buildings traced from imagery beside the mapped ones, over Overture's land cover at
    /// the small scales and under the canopy of a canopy height map.
    Overture,
}

impl Flavor {
    /// The variable a flavor is chosen by, for the recipes here and for the document, which
    /// reads it in `map/flavor.js`.
    pub const VARIABLE: &str = "ARPENTRY_FLAVOR";

    /// The flavor of this name, `openstreetmap` or `overture`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "openstreetmap" => Some(Self::OpenStreetMap),
            "overture" => Some(Self::Overture),
            _ => None,
        }
    }

    /// The collections the recipes are derived from.
    fn elements(self) -> Elements {
        match self {
            Self::OpenStreetMap => Elements {
                points: arpentry_import::POINTS,
                lines: arpentry_import::LINES,
                areas: arpentry_import::AREAS,
                identified: true,
                addressed: false,
            },
            Self::Overture => Elements {
                points: overture::POINTS,
                lines: overture::LINES,
                areas: overture::AREAS,
                identified: false,
                addressed: true,
            },
        }
    }

    /// What the gazetteer is built from: the same three collections, and whose they are.
    fn gazetteer(self) -> arpentry_gazetteer::Source {
        match self {
            Self::OpenStreetMap => arpentry_gazetteer::Source::OPENSTREETMAP,
            Self::Overture => arpentry_gazetteer::Source {
                points: overture::POINTS,
                lines: overture::LINES,
                areas: overture::AREAS,
                origin: arpentry_gazetteer::Origin::Overture,
            },
        }
    }
}

/// The three collections the recipes are derived from: every point, line and area of a
/// source, tagged as OpenStreetMap tags them.
#[derive(Debug, Clone, Copy)]
struct Elements {
    points: &'static str,
    lines: &'static str,
    areas: &'static str,
    /// Whether a feature's identifier is the OpenStreetMap element's, as the import of
    /// OpenStreetMap stores it, which a point then says for the page to link to.
    identified: bool,
    /// Whether the addresses are points apart from the buildings, which then take their
    /// number from the address standing in them. OpenStreetMap's buildings say their own,
    /// and are drawn with it or with none; Overture's say none, its addresses being a theme
    /// of their own.
    addressed: bool,
}

/// The recipes of the basemap of a flavor.
#[must_use]
pub fn recipes(flavor: Flavor) -> Recipes {
    let mut recipes = Recipes::new();
    let from = flavor.elements();
    if flavor == Flavor::Overture {
        overture::add(&mut recipes);
    }

    // Subjects: a way already covered by a multipolygon with the same key is left out.
    for key in SUBJECTS {
        let covered = format!("_covered:{key}");
        recipes.map(key, from.areas, VERSION, move |f| {
            (f.has(key) && !f.has(&covered)).then(|| f.to_owned())
        });
    }
    for key in LINE_SUBJECTS {
        recipes.map(key, from.lines, VERSION, move |f| {
            f.has(key).then(|| f.to_owned())
        });
    }

    // The administrative borders, each way once, at its level, and none at sea.
    recipes.join(
        BORDERS,
        from.lines,
        &[WATER_POLYGONS],
        0.0,
        VERSION,
        |f, probes| {
            let level = border_level(|key| f.get(key))?;
            let line = f.geometry();
            if at_sea(f, &line, probes) {
                return None;
            }
            Some(Feature::new(line).with("admin_level", Value::from(level.to_string())))
        },
    );

    points(&mut recipes, from);

    // The ocean: every water polygon is water, which the document reads as one tag, and
    // the grid cell the file records for it is not drawn. Below zoom 10, the simplified
    // polygons made into a level per zoom.
    recipes.map("ocean", WATER_POLYGONS, VERSION, |f| {
        Some(Feature::new(f.geometry()).with("ocean", Value::from("water")))
    });
    recipes.whole(
        "ocean.simplified",
        &[SIMPLIFIED_WATER_POLYGONS],
        ocean::VERSION,
        |mut collected| ocean::levels(collected.take(SIMPLIFIED_WATER_POLYGONS)),
    );

    // The ice of Antarctica is glacier, as OpenStreetMap takes it to be; the grid cell the
    // file records for it is not drawn. Below zoom 10, a level per zoom.
    recipes.map("icesheet", ICESHEET_POLYGONS, VERSION, |f| {
        Some(Feature::new(f.geometry()).with("natural", Value::from("glacier")))
    });
    icesheet::add(&mut recipes, ICESHEET_POLYGONS);

    buildings(&mut recipes, from);

    // The gazetteer: what the map is searched by name through. Its recipes read nothing but
    // the three collections every other recipe here is derived from, so they are the same
    // for both flavors.
    recipes.extend(arpentry_gazetteer::recipes(flavor.gazetteer()));

    match flavor {
        Flavor::OpenStreetMap => {}
        Flavor::Overture => {
            // The land cover, by its class, under the name of the source layer that draws it.
            // Read from the import itself: the land cover has no tag of OpenStreetMap's to
            // be said in, and is no area of the tagged collection.
            // A collection for each band: the one made for the small scales, and the rest.
            for (name, small_scales) in [("landcover", true), ("landcover.detail", false)] {
                recipes.map(name, arpentry_import::OVERTURE_AREAS, VERSION, move |f| {
                    let made_for_small_scales = matches!(
                        f.get("max_zoom"),
                        Some(ValueRef::Integer(zoom)) if zoom <= LAND_COVER_MAX_ZOOM
                    );
                    if f.get("type") != Some(ValueRef::String("land_cover"))
                        || made_for_small_scales != small_scales
                    {
                        return None;
                    }
                    let class = f.get("subtype")?;
                    Some(Feature::new(f.geometry()).with("landcover", Value::from(class)))
                });
            }
            // The canopy is trees, which the document reads as one tag, as it reads the ocean.
            recipes.map("canopy", CANOPY_HEIGHT, VERSION, |f| {
                Some(Feature::new(f.geometry()).with("canopy", Value::from("tree")))
            });
        }
    }

    recipes
}

/// The recipes of the places and the points of interest: `point.node`, the cities the cells
/// name, and `point.area`.
fn points(recipes: &mut Recipes, from: Elements) {
    // Places and points of interest. A node naming a country or a division of one looks for
    // its outline among the areas, which is the one way the two meet: an outline cannot find
    // the node its name is written at. Reach is zero because an outline holding the node
    // meets its envelope.
    recipes.join(
        "point.node",
        from.points,
        &[from.areas],
        0.0,
        POINT_VERSION,
        move |f, probes| {
            let point = point(f, f.to_owned(), outline(f, probes, from), from);
            (!cities::is_city(&point)).then_some(point)
        },
    );
    // The cities, which the cells name: each looks for the cities that outrank it in the
    // cells it lies in, so the cities are a collection of their own, small enough for a
    // probe reaching across a continent. A city has no outline to look for.
    recipes.map(cities::CITIES, from.points, POINT_VERSION, move |f| {
        // Asked of the tag before anything is copied: most points are no place.
        if !cities::is_settlement(text(f, "place")) {
            return None;
        }
        let point = point(f, f.to_owned(), None, from);
        cities::is_city(&point).then_some(point)
    });
    recipes.join(
        cities::POINTS,
        cities::CITIES,
        &[cities::CITIES],
        cities::reach(),
        POINT_VERSION,
        |f, probes| Some(cities::thin(f, probes)),
    );
    recipes.map("point.area", from.areas, POINT_VERSION, move |f| {
        let place = PLACES
            .iter()
            .any(|key| f.has(key) && !f.has(&format!("_covered:{key}")));
        if !place {
            return None;
        }
        let at = label_point(&f.geometry())?;
        Some(point(f, f.to_owned().with_geometry(at), None, from))
    });
}

/// The recipes of the buildings: the parts they are modelled in, and each building with its
/// zone and how it stands.
fn buildings(recipes: &mut Recipes, from: Elements) {
    // The parts buildings are modelled in, for the outline each stands within to find.
    recipes.map(BUILDING_PARTS, from.areas, VERSION, |f| {
        (part(f) && !underground(f)).then(|| f.to_owned())
    });

    // The zone each building stands in: the smallest landuse area holding its label point.
    // And how it stands, unless it is an outline its parts stand in place of.
    let mut around = vec!["landuse", BUILDING_PARTS];
    if from.addressed {
        around.push(from.points);
    }
    recipes.join(
        "building",
        from.areas,
        &around,
        0.0,
        VERSION,
        move |f, probes| {
            if !(f.has("building") || f.has("building:part")) || underground(f) {
                return None;
            }
            let footprint = f.geometry();
            let at = label_point(&footprint)?;
            // Most buildings stand in one zone, which is then the smallest without measuring
            // it: the areas are compared, and so decoded, only where zones overlap.
            let zone = probes
                .containing("landuse", at, |_| true)
                .min_by(|a, b| area(&a.geometry()).total_cmp(&area(&b.geometry())))
                .and_then(|zone| zone.get("landuse").map(Value::from));
            let building = f.to_owned().with("zoning", zone);
            let building = match from
                .addressed
                .then(|| house_number(f, &footprint, probes, from))
            {
                Some(Some(number)) => building.with("addr:housenumber", Value::from(number)),
                _ => building,
            };
            let parts = probes
                .query(BUILDING_PARTS, f.envelope())
                .map(|part| part.geometry());
            if !part(f) && modelled(&footprint, parts) {
                return Some(building);
            }
            Some(stand(building))
        },
    );
}

/// The level a way is drawn at as a border, given how to look up its tags: the lowest of
/// the one its own tags give it and the ones its boundary relations do, which the import
/// records as [`BOUNDARY_LEVEL`]. `None` when it is no administrative border, or one the
/// map does not draw.
///
/// - The levels disagree now and then, either way: a way tagged as a municipal border that
///   a district's relation holds, one tagged as a district's that a region's does. The
///   lowest is the one it is drawn at. A border between two countries is also one between
///   two of their states, and drawn as the states', the countries' would have a gap at the
///   zooms that draw countries alone.
/// - Only `boundary=administrative` gives a way a level of its own. The same key tags
///   postal codes, protected areas and time zones, and an `admin_level` beside
///   `boundary=historic` is a level that was.
/// - A way that says it is disputed, `boundary=disputed`, is not drawn, whatever relations
///   list it: drawn as a border, it would settle what the map takes no side in. It was not
///   drawn before relations were read either.
/// - The coastline is no border where a boundary follows it: the coast says where the land
///   ends, and a border drawn along it outlines every shore as a frontier.
fn border_level<'a>(tag: impl Fn(&str) -> Option<ValueRef<'a>>) -> Option<u8> {
    let is = |key: &str, value: &str| tag(key) == Some(ValueRef::String(value));
    if is("boundary", "disputed") || is("natural", "coastline") {
        return None;
    }
    let own = match tag("admin_level") {
        Some(ValueRef::String(level)) if is("boundary", "administrative") => {
            level.trim().parse().ok()
        }
        _ => None,
    };
    let held = match tag(BOUNDARY_LEVEL) {
        Some(ValueRef::Integer(level)) => u8::try_from(level).ok(),
        _ => None,
    };
    own.into_iter().chain(held).min()
}

/// Whether most of a line runs at sea: more than half its length in the water polygons,
/// the ocean as the coastline bounds it.
///
/// OpenStreetMap maps the limit of territorial waters, twelve nautical miles out, as part of
/// a country's boundary, and the line between two countries' waters likewise. Drawn as
/// borders, they ring every coast with a line that reads as a frontier on land. Mappers
/// often tag such a way `maritime=yes`, but not always, and the ways a boundary lists need
/// carry no tags at all; where a way lies does not depend on how it was tagged. A lake is
/// no sea, so a border across Lake Geneva or the Great Lakes is drawn. A way is kept or left
/// out whole: a border that reaches the coast ends there as a rule, and where a way runs
/// along the shore, a part of it kept and a part left out would draw the shore dashed.
fn at_sea(feature: &FeatureRef<'_>, line: &Geometry<f64>, probes: &Probes<'_>) -> bool {
    // Inland, where most borders are, no water polygon comes near, and none is decoded.
    if probes
        .query(WATER_POLYGONS, feature.envelope())
        .next()
        .is_none()
    {
        return false;
    }
    // The import stores a way as one line.
    let Geometry::LineString(line) = line else {
        return false;
    };
    let (mut wet, mut total) = (0.0, 0.0);
    for segment in line.lines() {
        let length = Euclidean.length(&segment);
        let middle = Point::from((segment.start + segment.end) / 2.0);
        if probes
            .containing(WATER_POLYGONS, middle, |_| true)
            .next()
            .is_some()
        {
            wet += length;
        }
        total += length;
    }
    wet > total / 2.0
}

/// The number of the address standing in a building, `None` when none does or when several
/// do with different numbers: a block with an entrance per number has no one number to be
/// drawn with at its middle.
fn house_number(
    building: &FeatureRef<'_>,
    footprint: &Geometry<f64>,
    probes: &Probes<'_>,
    from: Elements,
) -> Option<String> {
    let mut numbers = probes
        .query(from.points, building.envelope())
        .filter_map(|address| {
            let number = text(&address, "addr:housenumber")?;
            let Geometry::Point(at) = address.geometry() else {
                return None;
            };
            footprint.contains(&at).then(|| number.to_owned())
        });
    let first = numbers.next()?;
    numbers.all(|other| other == first).then_some(first)
}

/// The collection of the building parts, which only the recipe of `building` reads.
const BUILDING_PARTS: &str = "building.part";

/// A part of a building: a piece of it with a shape and a height of its own, as the Simple 3D
/// Buildings scheme models one. The outline it stands within is then only a footprint.
fn part(feature: &FeatureRef<'_>) -> bool {
    feature
        .get("building:part")
        .is_some_and(|value| value != ValueRef::String("no"))
}

/// Whether an outline is modelled in the parts standing within it: whether they cover most
/// of it. Simple 3D Buildings has them cover all of it, and tags the outline with the height
/// of the tallest, which stood up beside them would bury the others. An outline with a part
/// or two, a church with its tower, is mapped as a building with a piece of it modelled: it
/// stands to its own height, and the tower rises out of it.
///
/// A part is within the outline that holds its label point, and is counted whole. Parts
/// stacked over one another count once each, which only a building modelled whole does.
fn modelled(outline: &Geometry<f64>, parts: impl Iterator<Item = Geometry<f64>>) -> bool {
    let covered: f64 = parts
        .filter(|part| label_point(part).is_some_and(|at| outline.contains(&at)))
        .map(|part| area(&part))
        .sum();
    covered >= area(outline) / 2.0
}

/// A storey, in metres, for a building that gives its levels rather than its height.
const STOREY: f64 = 3.0;

/// The height, in metres, of a building that gives neither: two storeys.
const HEIGHT: f64 = 6.0;

/// The kinds of building that have one storey as a rule, and stand one storey high when they
/// give neither a height nor storeys: two would make a garden of huts as tall as the houses
/// beside it. Most of the buildings that give nothing are houses, which two storeys suit.
const SINGLE_STOREY: [&str; 12] = [
    "allotment_house",
    "cabin",
    "carport",
    "container",
    "garage",
    "garages",
    "hut",
    "kiosk",
    "roof",
    "service",
    "shed",
    "toilets",
];

/// The thickness, in metres, of a roof with nothing under it that says where it starts.
const ROOF: f64 = 1.0;

/// The building standing: `extrusion:height`, in metres from the ground to its top, and
/// `extrusion:base`, where it starts when that is above the ground, as a part over an arcade
/// does. Measured by its tags as the Java project's view measured it, a height before a
/// number of storeys, and the storeys only when no height can be read.
fn stand(building: Feature) -> Feature {
    let measured = |metres: [&str; 2], levels: &str| {
        let read = |key: &str| building.get(key).and_then(|value| number(value.as_ref()));
        metres
            .into_iter()
            .find_map(read)
            .or_else(|| read(levels).map(|levels| levels * STOREY))
    };
    let kind = building
        .get("building")
        .or_else(|| building.get("building:part"))
        .and_then(Value::as_str);
    let storeys = if kind.is_some_and(|kind| SINGLE_STOREY.contains(&kind)) {
        STOREY
    } else {
        HEIGHT
    };
    // A roof stands on posts, or on walls drawn apart, so what it leaves unsaid is drawn as
    // the roof alone rather than as a block of the open space under it. Anything else stands
    // on the ground unless it says otherwise, as high as its kind when it does not say.
    let roof = kind == Some("roof");
    let base = measured(["min_height", "building:min_height"], "building:min_level");
    let height = measured(["height", "building:height"], "building:levels");
    let (base, height) = match (base, height) {
        (Some(base), Some(height)) => (base, height),
        (Some(base), None) => (base, base + if roof { ROOF } else { storeys }),
        (None, Some(height)) => (if roof { height - ROOF } else { 0.0 }, height),
        (None, None) => (if roof { storeys - ROOF } else { 0.0 }, storeys),
    };
    let base = base.max(0.0);
    // Never under its base, which would turn it inside out.
    let height = height.max(base);
    building
        .with("extrusion:height", Value::Float(height))
        .with("extrusion:base", (base > 0.0).then_some(Value::Float(base)))
}

/// A building below ground: nothing above it would be drawn over it.
fn underground(feature: &FeatureRef<'_>) -> bool {
    feature
        .get("layer")
        .and_then(|layer| number(layer))
        .is_some_and(|layer| layer < 0.0)
}

/// A point as the basemap draws it: the element it was drawn from, its rank when it names
/// a place, and the zooms it is drawn at.
fn point(
    from: &FeatureRef<'_>,
    feature: Feature,
    outline: Option<Outline>,
    elements: Elements,
) -> Feature {
    let element = elements.identified.then(|| {
        let kind = match from.id() & 3 {
            0 => "node",
            1 => "way",
            _ => "relation",
        };
        ((from.id() >> 2).to_string(), kind)
    });
    let rank = feature.has("place").then(|| place_rank(&feature));
    let minzoom = minzoom(&feature, rank, outline);
    feature
        .with(
            "osm_id",
            element.as_ref().map(|(id, _)| Value::from(id.as_str())),
        )
        .with(
            "osm_type",
            element.as_ref().map(|(_, kind)| Value::from(*kind)),
        )
        .with("rank", rank.map(Value::Float))
        .with_zooms(Zooms::new(minzoom, Zooms::ALL.end()).unwrap_or(Zooms::ALL))
}

/// What a place is worth, in people: its population, or what its class is usually worth when
/// it states none, raised for the seat of a country or of a state, and for a place notable
/// enough to have an encyclopedia entry.
///
/// It orders the names of one class where they compete for room, and it is the bar a
/// settlement clears on the [`LADDER`]. A city is among the best of its cell by it, and a
/// country or a division of one is named from the room its outline gives its name, so for
/// those it only orders.
fn place_rank(feature: &Feature) -> f64 {
    let population = feature
        .get("population")
        .and_then(|value| number(value.as_ref()))
        .unwrap_or(0.0);
    let class = match feature.get("place").and_then(Value::as_str) {
        // Low enough that a microstate is worth its people: a country is named from the room
        // its outline gives it, and its rank only orders it among the others. Every country
        // node but five says how many live in it.
        Some("country") => 10_000.0,
        Some("state" | "province") => 1_000_000.0,
        Some("district" | "county") => 200_000.0,
        // Any named stretch of country is a region, the Chablais as much as Lombardy, so one
        // that says nothing else is worth no more than a city of unknown size; a region that
        // is a division of its country is named from its outline, and says how many live in
        // it.
        Some("municipality" | "city" | "region") => 50_000.0,
        Some("town" | "suburb") => 5_000.0,
        Some("quarter") => 2_000.0,
        Some("neighbourhood") => 1_000.0,
        Some("village") => 500.0,
        Some("hamlet") => 100.0,
        Some("isolated_dwelling") => 20.0,
        Some("locality") => 10.0,
        _ => 0.0,
    };
    let notable = if feature.has("wikipedia") || feature.has("wikidata") {
        1.5
    } else {
        1.0
    };
    population.max(class) * seat(feature) * notable
}

/// What being a seat of government adds to a place's worth.
///
/// `capital` holds the `admin_level` of what a place is the seat of, and `yes` for a country.
/// A country's capital stands for the country, and a state's for the state, which their
/// population alone does not say: Washington has fewer people than Jacksonville. The seat of
/// anything smaller, a county town or a district's, is worth what its people are; the
/// planet tags 4,000 cities `capital=6`, and raising them all raised none. A country or a
/// state tagged with the name of its capital is the seat of nothing.
fn seat(feature: &Feature) -> f64 {
    let Some(capital) = feature.get("capital").and_then(Value::as_str) else {
        return 1.0;
    };
    let levels = || capital.split(';').map(str::trim);
    if levels().any(|level| matches!(level, "yes" | "2")) {
        4.0
    } else if levels().any(|level| matches!(level, "3" | "4")) {
        1.5
    } else {
        1.0
    }
}

/// The rank a settlement needs to be named at each zoom from 2 to 13.
///
/// The ladder halves or so every zoom while tiles quarter, so a place keeps its place on the
/// map for several zooms after it first appears, and names arrive at a pace a reader can
/// follow. The first rungs are set by what a tile holds: at zoom 2 the cities of the world's
/// first rank and the capitals of its larger countries, some forty in the tile over Europe
/// and Africa beside the countries' names; at 3 the capitals of the middling countries,
/// Washington among them.
///
/// A city, a settlement the ladder names by zoom 8, is named by the room in its cell rather
/// than by the ladder alone: a zoom earlier when its cell has room for it, and as late as 8
/// when it has none. No one bar serves both the tiles over eastern China, where China's
/// prefectures carry their countryside's people, and those over North America, whose cities
/// count the city proper; see [`cities`].
const LADDER: [(u8, f64); 12] = [
    (2, 10_000_000.0),
    (3, 4_000_000.0),
    (4, 1_500_000.0),
    (5, 600_000.0),
    (6, 250_000.0),
    (7, 120_000.0),
    (8, 60_000.0),
    (9, 30_000.0),
    (10, 12_000.0),
    (11, 5_000.0),
    (12, 1_500.0),
    (13, 400.0),
];

/// The zoom from which every point is drawn.
const EVERY_POINT: u8 = 14;

/// The room a country's name needs, in square pixels: a country is named from the first zoom
/// at which its outline covers this much of the screen. Some 32 pixels square, which holds a
/// country's name at zoom 1 in the type it is set in there, letting it run over a border where
/// the country is narrower than its name. The largest countries, Greenland among them, have it
/// at zoom 0, a country the size of Switzerland at 4, and Andorra or Liechtenstein not before
/// 7. An outline takes in the country's territorial sea, so a coast adds to the room.
const COUNTRY_ROOM: f64 = 1_000.0;

/// The room a division's name needs: three times a country's. A state is the third voice on
/// the map of a continent, after the countries and the cities, and is named where it leaves
/// them room: the larger states of the United States, Canada, Russia or China from zoom 3,
/// the larger Länder of Germany from 4, the larger cantons of Switzerland from 6.
const DIVISION_ROOM: f64 = 3_000.0;

/// The zoom a country is named from when no outline was found for it: a disputed one, mapped
/// without a boundary of its own, or one whose boundary did not assemble. Late, because most
/// are small, and not so late that a large one is lost.
const UNMEASURED_COUNTRY: u8 = 4;

/// The zoom from which the seas are named, which tell the parts of an ocean apart once the
/// world is wide enough to show them. A sea is a point in OpenStreetMap, with nothing to say
/// how large it is, so the Mediterranean and the Camotes Sea arrive together, and the sea's
/// name gives way to anything on land that wants the room.
const SEA: u8 = 3;

/// The kinds of place named after an area with a boundary of its own, which is what they are
/// measured by.
const AREA_PLACES: [&str; 6] = [
    "country", "state", "province", "region", "county", "district",
];

/// The outline of the area a place names: the administrative boundary that is the same thing
/// as its node, as far as naming it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Outline {
    /// Its `admin_level`, or 0 where it states none that is a level.
    level: u8,
    /// The area it covers, in square metres of Web Mercator: the room it gives a name on the
    /// screen, which in the far north is many times what its size on the ground would give.
    area: f64,
}

impl Outline {
    /// Whether it is a first-level division of a country: a state, a province, a region in
    /// the sense of a constitution. Nearly every country maps those at level 4 and a few at
    /// 3; a place tagged `region` with no such boundary is a name for a stretch of country,
    /// the Costa Brava or the Oklahoma panhandle, which a map of a continent leaves out.
    fn is_first_level(self) -> bool {
        matches!(self.level, 3 | 4)
    }

    /// The first zoom at which it covers `room` square pixels of the screen.
    fn zoom(self, room: f64) -> u8 {
        (0..EVERY_POINT)
            .find(|&zoom| self.area >= room * pixel(zoom).powi(2))
            .unwrap_or(EVERY_POINT)
    }
}

/// The outline of the area a node names, if it names one: the administrative boundary holding
/// the node that is the same thing.
///
/// OpenStreetMap says the two are one thing by giving them one Wikidata item, which is how
/// the gazetteer pairs a city with its municipality. A node that gives none is paired by its
/// name, which is how a fifth of the states are mapped, most of them in Africa and South
/// America. Where several boundaries are the same item, the deepest is the outline.
fn outline(feature: &FeatureRef<'_>, probes: &Probes<'_>, from: Elements) -> Option<Outline> {
    let place = text(feature, "place")?;
    if !AREA_PLACES.contains(&place) {
        return None;
    }
    let Geometry::Point(at) = feature.geometry() else {
        return None;
    };
    let (item, name) = (text(feature, "wikidata"), text(feature, "name"));
    // Asked of the tags before any shape is decoded: most boundaries around a node are other
    // things.
    let same = |boundary: &FeatureRef<'_>| {
        text(boundary, "boundary") == Some("administrative")
            && match item {
                Some(item) => text(boundary, "wikidata") == Some(item),
                None => name.is_some() && text(boundary, "name") == name,
            }
    };
    probes
        .containing(from.areas, at, same)
        .map(|boundary| Outline {
            level: text(&boundary, "admin_level")
                .and_then(|level| level.parse().ok())
                .unwrap_or(0),
            area: area(&boundary.geometry()),
        })
        .max_by_key(|outline| outline.level)
}

fn text<'a>(feature: &FeatureRef<'a>, key: &str) -> Option<&'a str> {
    feature.get(key).and_then(|value| value.as_str())
}

/// The first zoom a point is drawn at: the zoom its place is named from, a fixed zoom for
/// the few landmarks that stand out before the rest, and the zoom from which every point is
/// drawn otherwise.
fn minzoom(feature: &Feature, rank: Option<f64>, outline: Option<Outline>) -> u8 {
    if let Some(rank) = rank {
        return named_from(feature, rank, outline);
    }
    let is = |key: &str, values: &[&str]| {
        feature
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|value| values.contains(&value))
    };
    if is("natural", &["peak", "volcano"]) || is("highway", &["motorway_junction"]) {
        10
    } else if is("tourism", &["wilderness_hut"]) || is("waterway", &["waterfall"]) {
        12
    } else if is("natural", &["spring"]) || is("railway", &["level_crossing"]) {
        13
    } else {
        EVERY_POINT
    }
}

/// The first zoom a place is named at.
///
/// A settlement is named from the zoom its rank reaches on the [`LADDER`]. A country or a
/// division of one is named from the zoom at which its outline holds its name, which no
/// population says: Greenland has the room of a continent and the people of a town, and a
/// microstate the reverse. And each kind of place has a zoom it is not named before, whatever
/// it measures, which keeps the map of a continent to its countries, its cities and the
/// states of its largest countries.
fn named_from(feature: &Feature, rank: f64, outline: Option<Outline>) -> u8 {
    let ladder = || {
        LADDER
            .iter()
            .find(|(_, needed)| rank >= *needed)
            .map_or(EVERY_POINT, |(zoom, _)| *zoom)
    };
    match feature.get("place").and_then(Value::as_str) {
        // What a map of the whole world is lettered with. A continent says how many live on
        // it, and the supercontinents mapped beside the seven, Eurasia, Afro-Eurasia and the
        // Americas, say nothing, which is what keeps them off it.
        Some("ocean") => 0,
        Some("continent") if feature.has("population") => 0,
        Some("sea") => SEA,
        // No country before zoom 1, which is the continents' and the oceans'.
        Some("country") => outline
            .map_or(UNMEASURED_COUNTRY, |outline| outline.zoom(COUNTRY_ROOM))
            .max(1),
        // A first-level division from zoom 3, where its country is a few hundred pixels
        // across, and any other from 6. A division with no outline, which is mostly a name
        // for a stretch of country rather than an area that governs itself, is ranked as a
        // settlement is.
        Some("state" | "province" | "region" | "county" | "district") => {
            let from = if outline.is_some_and(Outline::is_first_level) {
                3
            } else {
                6
            };
            outline
                .map_or_else(ladder, |outline| outline.zoom(DIVISION_ROOM))
                .max(from)
        }
        // The parts of a city wait for a map of the city, however many live in them: China
        // maps its cities' districts as suburbs of a million people each.
        Some("suburb" | "quarter" | "neighbourhood" | "borough") => ladder().max(9),
        // A league of countries is not a place on the map.
        Some("supranational_union") => EVERY_POINT,
        _ => ladder(),
    }
}

/// A value read as a number, as OpenStreetMap writes them: text, with a comma for a decimal
/// point now and then, and sometimes a unit after it.
fn number(value: ValueRef<'_>) -> Option<f64> {
    match value {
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
    use geo::point;

    use super::*;

    fn tagged(tags: &[(&str, &str)]) -> Feature {
        tags.iter().fold(
            Feature::new(point!(x: 0.0, y: 0.0).into()),
            |feature, (k, v)| feature.with(k, Value::from(*v)),
        )
    }

    fn rank(tags: &[(&str, &str)]) -> f64 {
        place_rank(&tagged(tags))
    }

    #[test]
    fn a_place_is_ranked_by_its_population_or_its_class() {
        // A population spelled with a space reads as its first digits, and the class is
        // worth more than that.
        assert!((rank(&[("place", "city"), ("population", "134 000")]) - 50_000.0).abs() < 1e-9);
        assert!((rank(&[("place", "city"), ("population", "134000")]) - 134_000.0).abs() < 1e-9);
        assert!((rank(&[("place", "village")]) - 500.0).abs() < 1e-9);
        // A microstate is worth its people, not a country's floor.
        let monaco = rank(&[
            ("place", "country"),
            ("population", "38350"),
            ("wikidata", "Q235"),
        ]);
        assert!((monaco - 57_525.0).abs() < 1e-9);
    }

    #[test]
    fn a_seat_is_raised_by_what_it_is_the_seat_of() {
        let city = |capital: &str| {
            rank(&[
                ("place", "city"),
                ("population", "100000"),
                ("capital", capital),
            ])
        };
        assert!((city("yes") - 400_000.0).abs() < 1e-9);
        assert!((city("2") - 400_000.0).abs() < 1e-9);
        assert!((city("4") - 150_000.0).abs() < 1e-9);
        assert!((city("4;6") - 150_000.0).abs() < 1e-9);
        // A county town is a town, and so is a city whose capital tag says no.
        assert!((city("6") - 100_000.0).abs() < 1e-9);
        assert!((city("no") - 100_000.0).abs() < 1e-9);
        // A country tagged with the name of its capital is the seat of nothing.
        let kazakhstan = [
            ("place", "country"),
            ("population", "20000000"),
            ("capital", "astana"),
        ];
        assert!((rank(&kazakhstan) - 20_000_000.0).abs() < 1e-9);
    }

    /// The zoom a point is first drawn at, for a place with no outline: for a city, the zoom
    /// the ladder alone names it from, which its cell then moves.
    fn zoom(tags: &[(&str, &str)]) -> u8 {
        let feature = tagged(tags);
        let rank = feature.has("place").then(|| place_rank(&feature));
        minzoom(&feature, rank, None)
    }

    #[test]
    fn a_rank_earns_a_settlement_a_zoom() {
        let city = |population: &str, capital: Option<&str>| {
            let mut tags = vec![
                ("place", "city"),
                ("population", population),
                ("wikidata", "Q1"),
            ];
            tags.extend(capital.map(|capital| ("capital", capital)));
            zoom(&tags)
        };
        // New York, then Washington, then Columbus, Ohio's capital, then Jacksonville, which
        // has more people than either of the capitals.
        assert_eq!(city("8336817", None), 2);
        assert_eq!(city("689545", Some("yes")), 3);
        assert_eq!(city("905748", Some("4")), 4);
        assert_eq!(city("949611", None), 5);
        // A county town is named when its people earn it.
        let county_town = [
            ("place", "town"),
            ("population", "20000"),
            ("capital", "6"),
            ("wikidata", "Q1"),
        ];
        assert_eq!(zoom(&county_town), 9);
        assert_eq!(zoom(&[("place", "city"), ("population", "400000")]), 6);
        assert_eq!(zoom(&[("place", "village")]), 13);
        assert_eq!(zoom(&[("place", "locality")]), EVERY_POINT);
        // Nothing but the continents, the oceans and the countries before zoom 2, however
        // many live there.
        assert_eq!(city("30000000", Some("yes")), 2);
    }

    #[test]
    fn each_kind_of_place_waits_for_its_zoom() {
        assert_eq!(zoom(&[("place", "ocean")]), 0);
        assert_eq!(zoom(&[("place", "sea")]), SEA);
        assert_eq!(zoom(&[("place", "continent"), ("population", "0")]), 0);
        // A supercontinent says nothing of its people, and is not lettered as a continent.
        assert_eq!(
            zoom(&[("place", "continent"), ("name", "Eurasia")]),
            EVERY_POINT
        );
        // A district of a million people waits for the map of its city.
        let district = [("place", "suburb"), ("population", "1000000")];
        assert_eq!(zoom(&district), 9);
        // A named stretch of country, which no boundary is, waits for a map of its valley; a
        // state whose boundary was not found, for a map of its country.
        assert_eq!(zoom(&[("place", "region"), ("wikidata", "Q1")]), 8);
        assert_eq!(zoom(&[("place", "state"), ("wikidata", "Q1")]), 6);
        assert_eq!(
            zoom(&[
                ("place", "supranational_union"),
                ("population", "463000000")
            ]),
            EVERY_POINT
        );
        // A country whose outline was not found.
        assert_eq!(
            zoom(&[("place", "country"), ("population", "60000000")]),
            UNMEASURED_COUNTRY
        );
        assert_eq!(zoom(&[("natural", "peak")]), 10);
        assert_eq!(zoom(&[("amenity", "cafe")]), EVERY_POINT);
    }

    /// The level a way with these tags is drawn at, held by boundaries whose lowest level
    /// is `held`.
    fn border(tags: &[(&str, &str)], held: Option<i64>) -> Option<u8> {
        let way = tagged(tags).with(BOUNDARY_LEVEL, held.map(Value::Integer));
        border_level(|key| way.get(key).map(Value::as_ref))
    }

    #[test]
    fn a_border_is_drawn_at_the_lowest_level_its_tags_and_relations_give() {
        // Tagged with a name and a source, and held by two countries.
        let parallel = [("name", "MB-ND Border"), ("source", "geobase")];
        assert_eq!(border(&parallel, Some(2)), Some(2));
        assert_eq!(border(&[], Some(4)), Some(4));
        // Tags that disagree with the relations, either way.
        let municipal = [("boundary", "administrative"), ("admin_level", "8")];
        assert_eq!(border(&municipal, Some(6)), Some(6));
        let district = [("boundary", "administrative"), ("admin_level", "6")];
        assert_eq!(border(&district, Some(8)), Some(6));
        // A way no relation holds is drawn as its tags say.
        assert_eq!(border(&district, None), Some(6));
    }

    #[test]
    fn only_an_administrative_border_is_drawn() {
        assert_eq!(border(&[("highway", "primary")], None), None);
        // A level beside another kind of boundary is not one; a relation's still is.
        let historic = [("boundary", "historic"), ("admin_level", "8")];
        assert_eq!(border(&historic, None), None);
        assert_eq!(border(&historic, Some(6)), Some(6));
        assert_eq!(border(&[("boundary", "postal_code")], None), None);
        let unreadable = [("boundary", "administrative"), ("admin_level", "6;8")];
        assert_eq!(border(&unreadable, None), None);
        assert_eq!(border(&unreadable, Some(8)), Some(8));
    }

    #[test]
    fn neither_a_disputed_way_nor_the_coast_is_drawn_as_a_border() {
        assert_eq!(border(&[("boundary", "disputed")], Some(2)), None);
        let coast = [
            ("natural", "coastline"),
            ("boundary", "administrative"),
            ("admin_level", "4"),
        ];
        assert_eq!(border(&coast, Some(2)), None);
    }

    #[test]
    fn an_outline_names_an_area_once_it_holds_the_name() {
        let named = |place: &str, level: u8, square_kilometres: f64| {
            let feature = tagged(&[("place", place)]);
            let rank = place_rank(&feature);
            let outline = Outline {
                level,
                area: square_kilometres * 1e6,
            };
            minzoom(&feature, Some(rank), Some(outline))
        };
        // Areas in Web Mercator. Greenland's room is a continent's, though not before zoom 1.
        assert_eq!(named("country", 2, 22_000_000.0), 1);
        assert_eq!(named("country", 2, 1_200_000.0), 2);
        // Switzerland, Liechtenstein and Monaco's land, which never holds its name before the
        // countries' names stop.
        assert_eq!(named("country", 2, 87_800.0), 4);
        assert_eq!(named("country", 2, 346.0), 8);
        assert_eq!(named("country", 2, 2.0), 11);
        // Texas, Bavaria, Graubünden, and Geneva.
        assert_eq!(named("state", 4, 947_000.0), 3);
        assert_eq!(named("state", 4, 163_000.0), 4);
        assert_eq!(named("state", 4, 15_100.0), 6);
        assert_eq!(named("state", 4, 600.0), 8);
        // A first-level division mapped at level 3, and a province that is not one.
        assert_eq!(named("region", 3, 163_000.0), 4);
        assert_eq!(named("province", 6, 163_000.0), 6);
        // A county that is a country's first division, as Romania's and Norway's are.
        assert_eq!(named("county", 4, 163_000.0), 4);
    }

    #[test]
    fn reads_numbers_as_mappers_write_them() {
        assert_eq!(number(ValueRef::String("12,5 m")), Some(12.5));
        assert_eq!(number(ValueRef::String("-1")), Some(-1.0));
        assert_eq!(number(ValueRef::String("many")), None);
        assert_eq!(number(ValueRef::Integer(3)), Some(3.0));
    }

    #[test]
    fn an_outline_stands_aside_for_parts_covering_most_of_it() {
        let shape = |x: f64, y: f64, width: f64, height: f64| -> Geometry<f64> {
            geo::Rect::new((x, y), (x + width, y + height))
                .to_polygon()
                .into()
        };
        let church = shape(0.0, 0.0, 40.0, 10.0);
        let tower = shape(0.0, 0.0, 10.0, 10.0);
        let nave = shape(10.0, 0.0, 30.0, 10.0);
        assert!(!modelled(&church, [tower.clone()].into_iter()));
        assert!(modelled(&church, [tower.clone(), nave].into_iter()));
        // A part of the neighbour's, met only by the outline's envelope, is not one of its own.
        let neighbour = shape(40.0, 0.0, 100.0, 10.0);
        assert!(!modelled(&church, [tower, neighbour].into_iter()));
    }

    #[test]
    fn a_building_stands_as_high_as_its_tags_say() {
        let stood = |tags: &[(&str, &str)]| {
            let building = stand(tagged(tags));
            let metres = |key: &str| building.get(key).and_then(|value| value.as_ref().as_f64());
            (metres("extrusion:base"), metres("extrusion:height"))
        };
        assert_eq!(stood(&[("building", "yes")]), (None, Some(HEIGHT)));
        // A height before a number of storeys, and the storeys when the height is unreadable.
        let both = [("height", "12,5 m"), ("building:levels", "7")];
        assert_eq!(stood(&both), (None, Some(12.5)));
        let unreadable = [("height", "tall"), ("building:levels", "7")];
        assert_eq!(stood(&unreadable), (None, Some(21.0)));
        // A part over an arcade starts above the ground, and never ends below where it starts.
        let raised = [("building:part", "yes"), ("building:min_level", "1")];
        assert_eq!(stood(&raised), (Some(3.0), Some(3.0 + HEIGHT)));
        let inverted = [("min_height", "10"), ("height", "4")];
        assert_eq!(stood(&inverted), (Some(10.0), Some(10.0)));
        // A shed that gives nothing has one storey, and a roof is a roof, not a block.
        assert_eq!(stood(&[("building", "shed")]), (None, Some(STOREY)));
        assert_eq!(stood(&[("building", "roof")]), (Some(2.0), Some(3.0)));
        let canopy = [("building", "roof"), ("height", "6")];
        assert_eq!(stood(&canopy), (Some(5.0), Some(6.0)));
        let floating = [("building", "roof"), ("building:min_level", "1")];
        assert_eq!(stood(&floating), (Some(3.0), Some(4.0)));
        // Anything else that gives its height stands on the ground.
        assert_eq!(
            stood(&[("building", "house"), ("height", "12")]),
            (None, Some(12.0))
        );
        let raised = [
            ("building:part", "roof"),
            ("min_height", "4"),
            ("height", "6"),
        ];
        assert_eq!(stood(&raised), (Some(4.0), Some(6.0)));
    }
}
