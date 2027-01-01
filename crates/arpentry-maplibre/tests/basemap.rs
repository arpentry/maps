//! Compiles the basemap's own map document.
//!
//! `data/basemap.json` is the map of the reference project's basemap, written out from its
//! JavaScript: fifty-seven layers over nineteen queried source layers and the four the
//! relief contributes. Compiling it is the whole of the map module at once, on the
//! document it was written for.

use arpentry_maplibre::map::{self, ChainKind, MapSpec};
use arpentry_maplibre::style::Style;
use arpentry_maplibre::tilejson::TileJson;

const BASEMAP: &str = include_str!("data/basemap.json");

fn basemap() -> MapSpec {
    MapSpec::parse(BASEMAP).unwrap()
}

#[test]
fn derives_the_style() {
    let spec = basemap();
    let style = map::style(&spec).unwrap();
    assert_eq!(style.layers.len(), spec.layers.len());
    assert_eq!(style.sources.keys().collect::<Vec<_>>(), ["arpentry"]);
    for layer in &style.layers {
        if layer.source_layer.is_some() {
            assert_eq!(layer.source.as_deref(), Some("arpentry"), "{}", layer.id);
        }
    }
    // The relief starts where its archive does, which the map declares once.
    let hillshade = style
        .layers
        .iter()
        .find(|l| l.id == "terrain_hillshade")
        .unwrap();
    assert_eq!(
        hillshade
            .minzoom
            .as_ref()
            .and_then(serde_json::Number::as_u64),
        Some(4)
    );
    // The style round-trips through JSON as a style.
    let json = serde_json::to_string(&style).unwrap();
    let reread: Style = serde_json::from_str(&json).unwrap();
    assert_eq!(reread, style);
    assert!(!json.contains("sourceQueries"));
}

#[test]
fn derives_the_tileset() {
    let tileset = map::tileset(&basemap()).unwrap();
    let ids: Vec<&str> = tileset
        .vector_layers
        .iter()
        .map(|l| l.id.as_str())
        .collect();
    assert_eq!(ids.len(), 23);
    assert!(ids.ends_with(&["hillshade", "contour", "bathymetry", "isobath"]));
    for layer in &tileset.vector_layers {
        let traced = ids.len() - ids.iter().position(|id| *id == layer.id).unwrap() <= 4;
        assert_eq!(layer.queries.is_empty(), traced, "{}", layer.id);
        assert!(!layer.fields.is_empty(), "{}", layer.id);
        for query in &layer.queries {
            assert!(query.minzoom < query.maxzoom);
            assert!(!query.attributes.is_empty(), "{}", layer.id);
            assert!(query.attributes.is_sorted(), "{}", layer.id);
        }
    }
    let building = tileset.layer("building").unwrap();
    assert!(building.fields.contains_key("building"));
    assert!(building.fields.contains_key("addr:housenumber"));
    assert_eq!(building.minzoom, Some(13));
    // The landuse below its chain's top reads the chain, a level per zoom.
    let landuse = tileset.layer("landuse").unwrap();
    assert_eq!(landuse.queries[0].from, "osm_landuse.z1");
    assert!(
        landuse
            .queries
            .iter()
            .any(|q| q.minzoom == 12 && q.from == "osm_landuse.z12")
    );
    assert!(
        landuse
            .queries
            .iter()
            .any(|q| q.minzoom == 13 && q.from == "osm_landuse")
    );
    // Only the relief credits are added to the data's.
    let attribution = tileset.attribution.as_deref().unwrap();
    assert!(attribution.contains("OpenStreetMap"));
    assert!(attribution.contains("Mapterhorn"));
    assert!(attribution.contains("GEBCO"));
    assert!(!tileset.feature_ids);
    // What a browser is shown carries no query.
    let tilejson = serde_json::to_string(&TileJson::from(&tileset)).unwrap();
    assert!(!tilejson.contains("queries"));
    assert!(tilejson.contains("\"id\":\"highway\""));
}

#[test]
fn derives_the_chains() {
    let chains = map::chains(&basemap()).unwrap();
    let sources: Vec<&str> = chains.iter().map(|c| c.source.as_str()).collect();
    assert_eq!(
        sources,
        [
            "osm_landuse",
            "osm_leisure",
            "osm_amenity",
            "osm_natural",
            "osm_waterway",
            "osm_railway",
            "osm_highway",
            "osm_route",
            "osm_boundary"
        ]
    );
    let highway = &chains[6].generalize;
    assert_eq!(highway.kind, ChainKind::Lines);
    assert_eq!(highway.lowest_level("motorway"), 4);
    assert_eq!(highway.lowest_level("residential"), 11);
    assert_eq!(chains[0].generalize.kind, ChainKind::Areas);
    assert_eq!(chains[0].generalize.levels(), 1..=12);
}
