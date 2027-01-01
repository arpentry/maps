//! The style specification: what a renderer reads.
//!
//! These are documents, kept as data that round-trips. What this crate does not model is
//! kept rather than dropped -- the `light` of a style, the `promoteId` of a source, a paint
//! property added by a later version of the specification -- because a style is read here
//! to be analysed and written back, not to be rendered. Numbers are kept as written, so a
//! zoom of `13` does not come back as `13.0`.
//!
//! The expressions inside a style stay JSON until something reads them: parsing every
//! property of every layer is most of the cost of reading a style, and an analysis reads
//! each one once.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value as Json};

/// A style: how a map presents itself, where its tiles come from, and its layers in the
/// order they are painted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Style {
    /// The version of the specification, which is 8.
    #[serde(default = "eight")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The longitude and the latitude the map opens at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<Vec<Number>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sprite: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyphs: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, StyleSource>,
    #[serde(default)]
    pub layers: Vec<StyleLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Json>,
    /// The members this crate does not model, kept so that the style writes back whole.
    #[serde(flatten)]
    pub extra: Map<String, Json>,
}

fn eight() -> u32 {
    8
}

impl Default for Style {
    fn default() -> Self {
        Style {
            version: 8,
            name: None,
            center: None,
            zoom: None,
            sprite: None,
            glyphs: None,
            sources: BTreeMap::new(),
            layers: Vec::new(),
            metadata: None,
            extra: Map::new(),
        }
    }
}

impl Style {
    /// Points every source read from a TileJSON at the TileJSON at `tilejson`, and moves
    /// what the style names on its tiles' own host -- its sprite and its glyphs -- to the
    /// host `tilejson` is on. A source holding its own data, as a mark does, stays as it is.
    ///
    /// A document names one host for its tiles and the files that go with them, and
    /// whatever serves the tiles serves those files beside them; this is how a style follows
    /// the tiles to wherever they are served. A relative `tilejson` moves them to the origin
    /// the style is read from. What the style names on any other host stays there.
    pub fn relocate(&mut self, tilejson: &str) {
        let own: Vec<String> = self
            .sources
            .values()
            .filter_map(|source| origin(source.url.as_deref()?).map(str::to_owned))
            .collect();
        for source in self.sources.values_mut() {
            if source.url.is_some() {
                source.url = Some(tilejson.to_owned());
            }
        }
        let to = origin(tilejson).unwrap_or_default();
        for url in [&mut self.sprite, &mut self.glyphs].into_iter().flatten() {
            if let Some(at) = origin(url).filter(|at| own.iter().any(|own| own == at)) {
                *url = format!("{to}{}", &url[at.len()..]);
            }
        }
    }
}

/// The scheme and host an absolute URL starts with, as in `https://example.com`; `None` for
/// a relative one. Cut rather than parsed, because a URL parser would escape the
/// `{fontstack}` braces of a glyphs template.
fn origin(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    Some(&url[..scheme.len() + "://".len() + rest.find('/').unwrap_or(rest.len())])
}

/// A layer: a group of rendering instructions applied to a source.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StyleLayer {
    pub id: String,
    /// The kind of layer: `fill`, `line`, `symbol`, `background`, and the rest.
    #[serde(rename = "type")]
    pub kind: String,
    /// The filter, as the expression it was written as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Json>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(
        default,
        rename = "source-layer",
        skip_serializing_if = "Option::is_none"
    )]
    pub source_layer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Map<String, Json>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paint: Option<Map<String, Json>>,
    /// The members this crate does not model, kept so that the layer writes back whole.
    #[serde(flatten)]
    pub extra: Map<String, Json>,
}

impl StyleLayer {
    /// A property of the layer, looked up in its paint and then in its layout.
    #[must_use]
    pub fn property(&self, name: &str) -> Option<&Json> {
        self.paint
            .as_ref()
            .and_then(|paint| paint.get(name))
            .or_else(|| self.layout.as_ref().and_then(|layout| layout.get(name)))
    }
}

/// A source: a collection of data that is a single input to layers.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StyleSource {
    /// The kind of source: `vector`, `raster`, `raster-dem`, `geojson`, and the rest.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Vec<Number>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    /// The members this crate does not model, kept so that the source writes back whole.
    #[serde(flatten)]
    pub extra: Map<String, Json>,
}

impl StyleSource {
    /// A vector source read from a TileJSON document at a URL.
    #[must_use]
    pub fn vector(url: Option<String>) -> Self {
        StyleSource {
            kind: "vector".to_owned(),
            url,
            ..StyleSource::default()
        }
    }

    /// A GeoJSON source holding no features: a mark, which the page fills in as it runs.
    #[must_use]
    pub fn empty_geojson() -> Self {
        StyleSource {
            kind: "geojson".to_owned(),
            extra: Map::from_iter([(
                "data".to_owned(),
                serde_json::json!({"type": "FeatureCollection", "features": []}),
            )]),
            ..StyleSource::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_a_style_with_members_it_does_not_model() {
        let json = r##"{"version":8,"name":"s","zoom":13,"sources":{"v":{"type":"vector","url":"u","promoteId":"id"}},"layers":[{"id":"l","type":"fill","source-layer":"s","minzoom":13,"paint":{"fill-color":"#000"},"metadata":{"group":"g"}}],"light":{"anchor":"map"}}"##;
        let style: Style = serde_json::from_str(json).unwrap();
        assert_eq!(style.layers[0].source_layer.as_deref(), Some("s"));
        assert_eq!(
            style.layers[0].minzoom.as_ref().unwrap().as_f64(),
            Some(13.0)
        );
        assert_eq!(style.extra["light"]["anchor"], "map");
        let written = serde_json::to_string(&style).unwrap();
        let reread: Style = serde_json::from_str(&written).unwrap();
        assert_eq!(reread, style);
        assert!(written.contains("\"zoom\":13,"), "{written}");
        assert!(written.contains("\"promoteId\":\"id\""), "{written}");
    }

    #[test]
    fn relocating_moves_what_the_style_names_on_its_tiles_host_with_them() {
        let json = r#"{"version":8,
            "sprite":"http://localhost:9000/assets/icons/icons",
            "glyphs":"https://fonts.example.com/{fontstack}/{range}.pbf",
            "sources":{"v":{"type":"vector","url":"http://localhost:9000/tiles.json"},
                       "m":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},
            "layers":[]}"#;
        let mut here: Style = serde_json::from_str(json).unwrap();
        here.relocate("/tiles.json");
        assert_eq!(here.sources["v"].url.as_deref(), Some("/tiles.json"));
        assert_eq!(here.sources["m"].url, None, "a mark is read from no url");
        assert_eq!(here.sprite.as_deref(), Some("/assets/icons/icons"));
        assert_eq!(
            here.glyphs.as_deref(),
            Some("https://fonts.example.com/{fontstack}/{range}.pbf"),
            "another host's files stay there"
        );

        let mut there: Style = serde_json::from_str(json).unwrap();
        there.relocate("http://example.org:8080/tiles.json");
        assert_eq!(
            there.sprite.as_deref(),
            Some("http://example.org:8080/assets/icons/icons")
        );
    }

    #[test]
    fn an_origin_is_the_scheme_and_host() {
        assert_eq!(
            origin("http://localhost:9000/fonts/{fontstack}/{range}.pbf"),
            Some("http://localhost:9000")
        );
        assert_eq!(origin("https://example.com"), Some("https://example.com"));
        assert_eq!(origin("/relative"), None);
    }
}
