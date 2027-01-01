//! The names of things in other languages, which the tiles carry beside the name each goes by
//! where it is, for a page that knows its reader to letter the map with (`map/languages.js`).

use std::collections::BTreeSet;
use std::path::Path;

use arpentry_maplibre::map::{self, MapSpec};
use arpentry_maplibre::tileset::Tileset;

fn spec() -> MapSpec {
    let entry = Path::new(env!("CARGO_MANIFEST_DIR")).join("map/map.js");
    let evaluation =
        arpentry_script::evaluate(&entry, []).unwrap_or_else(|error| panic!("{error}"));
    MapSpec::parse(&evaluation.json).unwrap()
}

/// The names in other languages a source layer carries at a zoom, whichever query reads them.
fn translations(tileset: &Tileset, layer: &str, zoom: u8) -> BTreeSet<String> {
    tileset
        .vector_layers
        .iter()
        .filter(|vector| vector.id == layer)
        .flat_map(|vector| &vector.queries)
        .filter(|query| (query.minzoom..query.maxzoom).contains(&zoom))
        .flat_map(|query| &query.attributes)
        .filter(|attribute| attribute.starts_with("name:"))
        .cloned()
        .collect()
}

#[test]
fn the_places_carry_their_names_in_the_listed_languages_at_every_zoom() {
    let tileset = map::tileset(&spec()).unwrap();
    let listed = translations(&tileset, "point", 0);
    for language in ["name:en", "name:de", "name:ja", "name:zh-Hant"] {
        assert!(
            listed.contains(language),
            "the places at zoom 0 carry {listed:?}"
        );
    }
    // A list, not every language OpenStreetMap names a country in.
    assert!(
        listed.len() < 40,
        "the places carry {} languages",
        listed.len()
    );
    for zoom in 1..=16 {
        assert_eq!(translations(&tileset, "point", zoom), listed, "zoom {zoom}");
    }
}

#[test]
fn the_water_and_the_land_carry_them_from_where_they_are_named() {
    let tileset = map::tileset(&spec()).unwrap();
    let listed = translations(&tileset, "point", 0);
    // The lakes and woods, the rivers, the parks and the land use are named from zoom 13.
    for layer in ["natural", "waterway", "leisure", "landuse"] {
        assert_eq!(
            translations(&tileset, layer, 13),
            listed,
            "{layer} at zoom 13"
        );
    }
}

#[test]
fn a_street_keeps_the_name_on_its_sign() {
    let tileset = map::tileset(&spec()).unwrap();
    for zoom in 0..=16 {
        assert!(
            translations(&tileset, "highway", zoom).is_empty(),
            "zoom {zoom}"
        );
    }
}

#[test]
fn the_style_letters_every_label_with_the_name_it_goes_by_where_it_is() {
    let style = map::style(&spec()).unwrap();
    for layer in &style.layers {
        let Some(field) = layer
            .layout
            .as_ref()
            .and_then(|layout| layout.get("text-field"))
        else {
            continue;
        };
        let read = field.to_string();
        // An ocean has no name of its own, and the English one stands in for it.
        let read = if layer.id == "point_ocean" {
            read.replace(r#"["get","name:en"]"#, "")
        } else {
            read
        };
        assert!(!read.contains("name:"), "{} reads {read}", layer.id);
    }
}
