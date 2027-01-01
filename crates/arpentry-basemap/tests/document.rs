//! The basemap's document reads what the import and the basemap's recipes write, and draws
//! at each scale what belongs there.

use std::collections::BTreeSet;
use std::path::Path;

use arpentry_basemap::Flavor;
use arpentry_maplibre::map::{self, Generalize, MapSpec};

/// The document of a flavor, evaluated as the program evaluates it: with the variable the
/// flavor is chosen by.
fn basemap(flavor: Flavor) -> MapSpec {
    let entry = Path::new(env!("CARGO_MANIFEST_DIR")).join("map/map.js");
    let name = match flavor {
        Flavor::OpenStreetMap => "openstreetmap",
        Flavor::Overture => "overture",
    };
    let env = [(Flavor::VARIABLE.to_owned(), name.to_owned())];
    let evaluation =
        arpentry_script::evaluate(&entry, env).unwrap_or_else(|error| panic!("{error}"));
    MapSpec::parse(&evaluation.json).unwrap()
}

/// The source layers a flavor's tiles carry.
fn source_layers(flavor: Flavor) -> BTreeSet<String> {
    let tileset = map::tileset(&basemap(flavor)).unwrap();
    tileset
        .vector_layers
        .iter()
        .map(|layer| layer.id.clone())
        .collect()
}

#[test]
fn every_collection_the_document_reads_is_written_by_something() {
    // The OpenStreetMap flavor reads the import's three collections as they are; the
    // Overture flavor reads none of its import directly, only what its recipes tag.
    let imported = [
        arpentry_import::POINTS,
        arpentry_import::LINES,
        arpentry_import::AREAS,
    ];
    every_collection_is_written(Flavor::OpenStreetMap, &imported);
    every_collection_is_written(Flavor::Overture, &[]);
}

fn every_collection_is_written(flavor: Flavor, imported: &[&str]) {
    let spec = basemap(flavor);
    let chains = arpentry_pipeline::chains(&spec).unwrap();
    let recipes = arpentry_basemap::recipes(flavor);

    let mut written: BTreeSet<String> = imported.iter().map(|name| (*name).to_owned()).collect();
    written.extend(recipes.names().map(str::to_owned));
    let levels: Vec<String> = chains.names().map(str::to_owned).collect();
    let distinct: BTreeSet<&String> = levels.iter().collect();
    assert_eq!(distinct.len(), levels.len(), "two chains write one level");
    written.extend(levels);

    let tileset = map::tileset(&spec).unwrap();
    for layer in &tileset.vector_layers {
        for query in &layer.queries {
            assert!(
                written.contains(&query.from),
                "{flavor:?}: {} reads {}",
                layer.id,
                query.from
            );
        }
    }
}

/// A layer either filters by something or has no filter. An empty filter is not one the
/// style specification knows, and a renderer refuses the whole style that holds one: the map
/// is then blank, at every zoom, which no test of a layer's own contents would show.
#[test]
fn no_layer_filters_by_nothing() {
    let entry = Path::new(env!("CARGO_MANIFEST_DIR")).join("map/map.js");
    let evaluation =
        arpentry_script::evaluate(&entry, []).unwrap_or_else(|error| panic!("{error}"));
    let document: serde_json::Value = serde_json::from_str(&evaluation.json).unwrap();
    for layer in document["layers"].as_array().expect("the layers") {
        let Some(filter) = layer.get("filter") else {
            continue;
        };
        let empty = filter.is_null() || filter.as_array().is_some_and(Vec::is_empty);
        assert!(!empty, "{} filters by nothing", layer["id"]);
    }
}

/// The flavors are one document: the Overture flavor draws the land cover and the canopy,
/// the OpenStreetMap flavor draws neither, and every other source layer is in both.
#[test]
fn the_flavors_differ_by_the_land_cover_and_the_canopy_alone() {
    let openstreetmap = source_layers(Flavor::OpenStreetMap);
    let overture = source_layers(Flavor::Overture);
    let only: Vec<&String> = overture.difference(&openstreetmap).collect();
    assert_eq!(only, ["canopy", "landcover", "landcover_detail"]);
    assert!(openstreetmap.is_subset(&overture));
}

/// In the Overture flavor the ground is the land cover of the whole world at every zoom,
/// Antarctica's ice included. Below zoom 6, where the map is of a continent or of the world,
/// it is all the land there is; OpenStreetMap's areas are drawn over it from 6, with the ice
/// sheet cut from its coastline, but for its lakes, which the land cover has not and which
/// are drawn at every zoom.
#[test]
fn the_small_scales_draw_the_land_cover_of_the_world() {
    let spec = basemap(Flavor::Overture);
    let tileset = map::tileset(&spec).unwrap();
    let zooms = |id: &str| -> (u8, u8) {
        let layer = tileset
            .vector_layers
            .iter()
            .find(|layer| layer.id == id)
            .unwrap_or_else(|| panic!("no source layer {id}"));
        let first = layer.queries.iter().map(|query| query.minzoom).min();
        let last = layer.queries.iter().map(|query| query.maxzoom).max();
        (first.unwrap(), last.unwrap())
    };
    assert_eq!(zooms("landcover"), (1, 8));
    assert_eq!(zooms("landcover_detail").0, 8);
    assert_eq!(zooms("natural").0, 1);
    for id in ["landuse", "leisure", "amenity", "icesheet"] {
        assert_eq!(zooms(id).0, 6, "{id}");
    }

    // The large lakes are `natural=water`: Superior, Victoria, Baikal and Ladoga reach the
    // small scales through this chain alone, and the Caspian through it and the ocean.
    let chains = map::chains(&spec).unwrap();
    let natural: &Generalize = &chains
        .iter()
        .find(|chain| chain.source == "natural")
        .unwrap()
        .generalize;
    let entering = |zoom: u8| -> Vec<&str> {
        natural
            .values
            .iter()
            .filter(|value| natural.admits(value, zoom))
            .map(String::as_str)
            .collect()
    };
    for zoom in natural.bottom..6 {
        assert_eq!(entering(zoom), ["water"], "natural at zoom {zoom}");
    }
    assert_eq!(entering(6).len(), natural.values.len(), "natural at zoom 6");
}

/// Where the globe has eased into Web Mercator, `MapLibre` already draws the middle of the screen
/// from the tiles of that zoom a tenth of a zoom before it, and builds each tile with the layers
/// drawn at the tile's zoom. So no fill or line stops at that zoom, or it is missing from the
/// middle of the screen a tenth of a zoom early; and none that its tiles begin at starts at it,
/// or the middle of the screen has it in its tiles and does not draw it. Just before zoom 6 the
/// middle of the screen had no land cover, no main roads and no ice: the land cover's tiles end
/// at 5, and OpenStreetMap's areas, the cased roads and the ice sheet waited for the map's 6.
#[test]
fn the_globe_hands_over_to_web_mercator_without_a_gap() {
    let spec = basemap(Flavor::default());
    let stops = spec
        .projection
        .as_ref()
        .and_then(|projection| projection["type"].as_array())
        .expect("the map eases its projection by zoom");
    assert_eq!(
        stops.last().and_then(serde_json::Value::as_str),
        Some("mercator")
    );
    let mercator = stops[stops.len() - 2].as_f64().expect("a zoom");

    let tileset = map::tileset(&spec).unwrap();
    let begins = |source_layer: &str| -> Option<f64> {
        let layer = tileset
            .vector_layers
            .iter()
            .find(|layer| layer.id == source_layer)?;
        let first = layer.queries.iter().map(|query| query.minzoom).min();
        first.or(layer.minzoom).map(f64::from)
    };
    let zoom = |number: Option<&serde_json::Number>| number.and_then(serde_json::Number::as_f64);

    for layer in map::style(&spec).unwrap().layers {
        if !matches!(layer.kind.as_str(), "fill" | "line") {
            continue;
        }
        assert_ne!(
            zoom(layer.maxzoom.as_ref()),
            Some(mercator),
            "{} stops where the globe has become Web Mercator",
            layer.id
        );
        let Some(source_layer) = layer.source_layer.as_deref() else {
            continue;
        };
        if begins(source_layer) == Some(mercator) {
            let minzoom = zoom(layer.minzoom.as_ref()).unwrap_or(0.0);
            assert!(
                minzoom < mercator,
                "{} starts with its tiles, at {mercator}",
                layer.id
            );
        }
    }
}
