//! The tileset: what a tile renderer reads.
//!
//! A loose reading of the TileJSON specification with the members a renderer needs beyond
//! it: the queries each source layer is made of, per range of zoom levels, and whether the
//! tiles carry feature identifiers. It is read inside this project and not handed to a
//! browser; [`tilejson`](crate::tilejson) is the part of it that is.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use crate::expression::Expression;

/// A tileset: the tiles, and how they are produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tileset {
    /// The version of the TileJSON specification, which is 2.2.0.
    #[serde(default = "tilejson")]
    pub tilejson: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(default)]
    pub tiles: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<u8>,
    /// The extent tiles are produced for, as west, south, east, north.
    #[serde(default)]
    pub bounds: Vec<f64>,
    /// The longitude, the latitude and the zoom a viewer opens at.
    #[serde(default)]
    pub center: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fillzoom: Option<u8>,
    /// The source layers, in the order the style first draws them, which is the order
    /// they are written into a tile.
    #[serde(default, rename = "vector_layers")]
    pub vector_layers: Vec<TilesetLayer>,
    /// Whether the tiles carry the identifier of each feature.
    ///
    /// Identifiers are unique by definition, so each one becomes its own entry in a tile's
    /// value dictionary and compresses about as badly as data can. On the basemap they are
    /// roughly a fifth of every tile, and no layer of the style reads them. A tileset
    /// written by hand keeps them, because something downstream may rely on them; one
    /// derived from a map does not, because the map says what is drawn and nothing draws
    /// with an identifier.
    #[serde(default = "yes", rename = "feature_ids")]
    pub feature_ids: bool,
    /// The members this crate does not model, kept so that the tileset writes back whole.
    #[serde(flatten)]
    pub extra: Map<String, Json>,
}

fn tilejson() -> String {
    "2.2.0".to_owned()
}

fn yes() -> bool {
    true
}

impl Default for Tileset {
    fn default() -> Self {
        Tileset {
            tilejson: tilejson(),
            name: None,
            description: None,
            version: None,
            attribution: None,
            template: None,
            legend: None,
            scheme: None,
            tiles: Vec::new(),
            grids: Vec::new(),
            data: Vec::new(),
            minzoom: None,
            maxzoom: None,
            bounds: Vec::new(),
            center: Vec::new(),
            fillzoom: None,
            vector_layers: Vec::new(),
            feature_ids: true,
            extra: Map::new(),
        }
    }
}

impl Tileset {
    /// The source layer with an id, or `None`.
    #[must_use]
    pub fn layer(&self, id: &str) -> Option<&TilesetLayer> {
        self.vector_layers.iter().find(|layer| layer.id == id)
    }
}

/// A source layer of the tiles: its attributes, and the queries that produce it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TilesetLayer {
    pub id: String,
    /// The attributes the features carry, each with its type.
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<u8>,
    /// The queries, in the order their features are written into the layer; none for a
    /// layer that is traced rather than queried.
    #[serde(default)]
    pub queries: Vec<TilesetQuery>,
}

/// A query producing part of a source layer over a range of zoom levels, from the first
/// one it applies to up to the first one beyond it.
///
/// What the query reads and keeps is fixed over the range: a query whose collection or
/// whose kept attributes change with the zoom is written as several of these.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TilesetQuery {
    pub minzoom: u8,
    pub maxzoom: u8,
    /// The collection read, by its name in the data directory.
    pub from: String,
    /// The condition a feature must satisfy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Expression>,
    /// A simplification tolerance, in tile pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simplify: Option<f64>,
    /// The attributes kept on a feature, sorted: what the style reads at these zooms and
    /// what a layer asks to be carried. Everything else is dropped.
    #[serde(default)]
    pub attributes: Vec<String>,
    /// When the query asks to drop what cannot be drawn: the attributes, sorted, of which a
    /// feature must carry at least one. `None` keeps every feature, which is also the
    /// answer when the style draws with no attribute at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawable: Option<Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_the_defaults() {
        let tileset: Tileset = serde_json::from_str(r#"{"name":"t"}"#).unwrap();
        assert_eq!(tileset.tilejson, "2.2.0");
        assert!(tileset.feature_ids);
        assert!(tileset.vector_layers.is_empty());
    }
}
