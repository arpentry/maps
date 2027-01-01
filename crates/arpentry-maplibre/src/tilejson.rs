//! TileJSON: the metadata of a tileset, as a browser reads it.
//!
//! The part of a [`Tileset`] a client is shown: where the tiles are, what they cover, and
//! which layers and attributes they carry, without the queries that produce them. Based on version 3.0.0 of the specification.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::tileset::Tileset;

/// The metadata of a tileset, for a client.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TileJson {
    #[serde(default)]
    pub tiles: Vec<String>,
    #[serde(default, rename = "vector_layers")]
    pub vector_layers: Vec<VectorLayer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fillzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheme: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// A source layer of the tiles, as a client sees it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VectorLayer {
    pub id: String,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<u8>,
}

/// The public part of a tileset.
impl From<&Tileset> for TileJson {
    fn from(tileset: &Tileset) -> Self {
        TileJson {
            tiles: tileset.tiles.clone(),
            vector_layers: tileset
                .vector_layers
                .iter()
                .map(|layer| VectorLayer {
                    id: layer.id.clone(),
                    fields: layer.fields.clone(),
                    description: layer.description.clone(),
                    minzoom: layer.minzoom,
                    maxzoom: layer.maxzoom,
                })
                .collect(),
            attribution: tileset.attribution.clone(),
            bounds: (!tileset.bounds.is_empty()).then(|| tileset.bounds.clone()),
            center: (!tileset.center.is_empty()).then(|| tileset.center.clone()),
            data: tileset.data.clone(),
            description: tileset.description.clone(),
            fillzoom: tileset.fillzoom,
            grids: tileset.grids.clone(),
            legend: tileset.legend.clone(),
            maxzoom: tileset.maxzoom,
            minzoom: tileset.minzoom,
            name: tileset.name.clone(),
            scheme: tileset.scheme.clone(),
            template: tileset.template.clone(),
            version: tileset.version.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tileset::{TilesetLayer, TilesetQuery};

    #[test]
    fn leaves_the_queries_behind() {
        let tileset = Tileset {
            name: Some("t".into()),
            vector_layers: vec![TilesetLayer {
                id: "l".into(),
                queries: vec![TilesetQuery {
                    minzoom: 0,
                    maxzoom: 1,
                    from: "secret".into(),
                    filter: None,
                    simplify: None,
                    attributes: Vec::new(),
                    drawable: None,
                }],
                ..TilesetLayer::default()
            }],
            ..Tileset::default()
        };
        let json = serde_json::to_string(&TileJson::from(&tileset)).unwrap();
        assert!(
            !json.contains("secret") && !json.contains("queries"),
            "{json}"
        );
        assert!(json.contains("\"id\":\"l\""));
    }
}
