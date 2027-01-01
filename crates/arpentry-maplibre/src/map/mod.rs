//! The map document, and what is derived from it.
//!
//! A map is described once, as a [`MapSpec`]: how it presents itself, where its tiles come
//! from, and its layers in the order they are painted. A layer says how it is drawn and,
//! for one layer per source layer, where its features come from. Everything else follows:
//!
//! - [`style`] is the layers with the extensions dropped and the properties every layer
//!   shares filled in.
//! - [`tileset`] is the queries those layers declare, each keeping the attributes the style
//!   reads at that zoom and no others, which [`demand()`] works out per zoom level.
//! - [`chains`] is the generalization chains the layers declare, each a series of
//!   collections named by [`level`], which a query reads below the zoom the chain ends at.
//!
//! Features come from collections in a data directory, which a query names in `from`. A
//! member that only made sense against a database -- `database`, `schema`, a query's
//! `where` -- is refused, because a renderer that ignored it would draw something other
//! than what the document says.
//!
//! What is not derived is refused rather than guessed: a source layer no layer declares,
//! or two declare, a member spelled the way the style specification spells it. The
//! messages say which member, in the document's own words.

mod chain;
mod compiler;
mod demand;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value as Json};

pub use chain::{Chain, ChainKind, Corners, Flow, Generalize, Pixels, chains, level};
pub use compiler::{style, tileset, tileset_to};
pub use demand::{Attributes, demand, draws};

use crate::expression::Expression;
use crate::{Error, Result};

/// A map described once: how it presents itself, where its tiles come from, and its
/// layers in the order they are painted.
///
/// The document has three parts, and every member belongs to exactly one of them. How the
/// map presents itself is the style specification's own vocabulary, spelled its way:
/// `name`, `center`, `zoom`, `sprite`, `glyphs`, `projection`, `sky`. Where its tiles come
/// from is [`Source`],
/// which is that specification's vector source with one member added, beside the `marks`
/// the page draws over them. The relief traced into archives beforehand is the two
/// [`Elevation`] blocks, which the browser never sees. Then the layers.
///
/// There is one list of layers and it is ordered, because paint order is global: the
/// basemap draws every background before any overlay and stacks tunnels, buildings, roads
/// and bridges in that sequence, so the order cannot be recovered from any grouping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawMapSpec")]
pub struct MapSpec {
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
    /// How the map is projected, as the style specification writes it: a projection, or an
    /// expression of the zoom that eases from one to another. Kept as written, since only
    /// the renderer reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projection: Option<Json>,
    /// The sky over the map and the atmosphere around a globe, as the style specification
    /// writes them. Kept as written, like the projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<Json>,
    /// The tiles the layers read. A map that declares none still has one, of the
    /// defaults, so that nothing downstream has to ask whether it is there.
    pub source: Source,
    /// The shading and the contours of the land, traced into an archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terrain: Option<Elevation>,
    /// The sea floor, traced into an archive.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bathymetry: Option<Elevation>,
    /// What the page marks on the map, which the tiles know nothing of: what a reader has
    /// chosen, say. Each is a source of its own, empty in the style, whose features the page
    /// sets as it runs; a layer draws one by naming it as its `source`. So how a mark looks
    /// is decided here, in every theme, and the page decides only what is marked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
    pub layers: Vec<MapLayer>,
}

impl MapSpec {
    /// Reads a map document.
    ///
    /// # Errors
    ///
    /// [`Error::Json`] if the text is not a map document, and [`Error::Invalid`] if it says
    /// something the format does not allow.
    pub fn parse(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    /// The archive a relief is read from, or `None` where the map declares none.
    #[must_use]
    pub fn elevation(&self, relief: Relief) -> Option<&Elevation> {
        match relief {
            Relief::Terrain => self.terrain.as_ref(),
            Relief::Bathymetry => self.bathymetry.as_ref(),
        }
    }
}

/// The members that used to sit at the top level, and where each of them went.
///
/// They describe the tiles rather than the map, and the style specification already has a
/// name for a document that describes tiles, so they moved into `source` under that
/// specification's spellings. A map that still declares them at the top level would
/// otherwise load, ignore them and serve the whole zoom range from nowhere.
const MOVED: [(&str, &str); 7] = [
    ("tilejson", "source.url"),
    ("tiles", "source.tiles"),
    ("bounds", "source.bounds"),
    ("minzoom", "source.minzoom"),
    ("maxzoom", "source.maxzoom"),
    ("attribution", "source.attribution"),
    ("feature_ids", "source.featureIds"),
];

/// The members that described the database the tiles were queried from. Tiles are now
/// rendered from collections in a data directory, which the renderer is given, so a map
/// that still names a database would be read as if it did not.
const DATABASE: [&str; 2] = ["database", "schema"];

/// A map as it is written, before what it leaves out is filled in and what it must not
/// say is refused.
#[derive(Deserialize)]
struct RawMapSpec {
    name: Option<String>,
    center: Option<Vec<Number>>,
    zoom: Option<Number>,
    sprite: Option<String>,
    glyphs: Option<String>,
    projection: Option<Json>,
    sky: Option<Json>,
    source: Option<Source>,
    terrain: Option<RawElevation>,
    bathymetry: Option<RawElevation>,
    #[serde(default)]
    marks: Vec<String>,
    #[serde(default)]
    layers: Vec<MapLayer>,
    #[serde(flatten)]
    unknown: Map<String, Json>,
}

impl TryFrom<RawMapSpec> for MapSpec {
    type Error = Error;

    fn try_from(raw: RawMapSpec) -> Result<Self> {
        for (member, moved) in MOVED {
            if raw.unknown.contains_key(member) {
                return Err(Error::invalid(format!(
                    "A map uses '{member}'; this format writes it as '{moved}', \
                     because it describes the tiles rather than the map."
                )));
            }
        }
        for member in DATABASE {
            if raw.unknown.contains_key(member) {
                return Err(Error::invalid(format!(
                    "A map declares '{member}', but tiles are rendered from the collections \
                     of a data directory, not from a database. Remove '{member}' and name \
                     a collection in each query's 'from'."
                )));
            }
        }
        let source = raw.source.unwrap_or_default();
        // A mark is a source of the style, so it cannot share the tiles' name there.
        if raw.marks.contains(&source.id) {
            return Err(Error::invalid(format!(
                "A map declares the mark '{}', which is the name of its source; name the \
                 mark something else.",
                source.id
            )));
        }
        // A relief travels in that source, so one that names no deepest level is read as
        // deep as the tiles go. Left shallower it would simply stop: the layers that read
        // it have no second source to overzoom for them.
        let terrain = traced(Relief::Terrain, raw.terrain, source.maxzoom)?;
        let bathymetry = traced(Relief::Bathymetry, raw.bathymetry, source.maxzoom)?;
        Ok(MapSpec {
            name: raw.name,
            center: raw.center,
            zoom: raw.zoom,
            sprite: raw.sprite,
            glyphs: raw.glyphs,
            projection: raw.projection,
            sky: raw.sky,
            source,
            terrain,
            bathymetry,
            marks: raw.marks,
            layers: raw.layers,
        })
    }
}

/// The members an elevation block used to trace the relief from on request. Relief is
/// traced once, into an archive, by its own program, and the renderer only reads that
/// archive; one that ignored these would serve no relief where the document asks for it.
const TRACING: [&str; 3] = ["dem", "demTileSize", "demMaxzoom"];

/// Fills in what a declared relief leaves out, and refuses one that says nowhere to read
/// it from. Checked here rather than in [`Elevation`] because only the map knows which of
/// its members an elevation was declared as, and a report has to name the member.
fn traced(relief: Relief, raw: Option<RawElevation>, maxzoom: u8) -> Result<Option<Elevation>> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let block = relief.block();
    if let Some(member) = TRACING
        .into_iter()
        .find(|member| raw.unknown.contains_key(*member))
    {
        return Err(Error::invalid(format!(
            "A map declares '{block}.{member}', but relief is not traced while tiles are \
             rendered. Trace it into an archive first, with arpentry-relief, and name that \
             archive in '{block}.tiles'."
        )));
    }
    if let Some(member) = raw.unknown.keys().next() {
        return Err(Error::invalid(format!(
            "A map declares '{block}.{member}', which is not a member of a relief: it takes \
             'tiles', 'minzoom', 'maxzoom' and 'attribution'."
        )));
    }
    let Some(tiles) = raw.tiles else {
        return Err(Error::invalid(format!(
            "A map that declares {block} says where the relief comes from, as \
             '{block}.tiles', an archive it was traced into with arpentry-relief."
        )));
    };
    Ok(Some(Elevation {
        tiles,
        minzoom: raw.minzoom,
        maxzoom: Some(raw.maxzoom.unwrap_or(maxzoom)),
        attribution: raw.attribution,
    }))
}

/// The tiles the layers read.
///
/// This is the vector source of the style specification: `url`, `tiles`, `bounds`,
/// `minzoom`, `maxzoom` and `attribution` mean there what they mean here, and are written
/// back out unchanged. There is one source and every layer reads it, so no layer names it.
/// The defaults are declared here rather than applied downstream, so that reading the
/// format is enough to know what an omitted member means.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Source {
    /// The name the style refers to the tiles by.
    #[serde(default = "default_id")]
    pub id: String,
    /// The URL the style reads the tileset from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The URL templates the tiles are served from.
    #[serde(default)]
    pub tiles: Vec<String>,
    /// The extent tiles are produced for, as west, south, east, north.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Vec<f64>>,
    /// The lowest zoom level tiles are produced for.
    #[serde(default)]
    pub minzoom: u8,
    /// The highest zoom level tiles are produced for.
    #[serde(default = "default_maxzoom")]
    pub maxzoom: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    /// Whether the tiles carry the identifier of each feature: off by default, because a
    /// style cannot draw with one, and identifiers are unique and so compress badly.
    #[serde(default, rename = "featureIds")]
    pub feature_ids: bool,
}

fn default_id() -> String {
    "arpentry".to_owned()
}

fn default_maxzoom() -> u8 {
    20
}

impl Default for Source {
    fn default() -> Self {
        Source {
            id: default_id(),
            url: None,
            tiles: Vec::new(),
            bounds: None,
            minzoom: 0,
            maxzoom: default_maxzoom(),
            attribution: None,
            feature_ids: false,
        }
    }
}

/// A subject the map traces from elevation, and the source layers it contributes.
///
/// There are two, and they are the same machinery pointed at the two halves of the world:
/// an archive of elevation, read over a range of zoom levels, traced into a couple of
/// layers. The land is shaded and contoured, because it has slopes steep enough to catch
/// the light. The sea is banded by depth and contoured, because it has not. Each
/// contributes exactly two source layers, and the same two in kind: regions, which say
/// what the surface is like in an area, and contours, which say where it crosses a height.
///
/// The layers are named here, in the format, because this is what tells the compiler that
/// a layer reading one of them is not a layer owing a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Relief {
    Terrain,
    Bathymetry,
}

impl Relief {
    /// Both reliefs, in the order they are declared.
    pub const ALL: [Relief; 2] = [Relief::Terrain, Relief::Bathymetry];

    /// The member of the map this is declared as, which is also how it is reported.
    #[must_use]
    pub fn block(self) -> &'static str {
        match self {
            Relief::Terrain => "terrain",
            Relief::Bathymetry => "bathymetry",
        }
    }

    /// The layer its regions are traced into: the shading of the land, the bands of depth
    /// of the sea. Both are nested areas a style paints over one another.
    #[must_use]
    pub fn regions(self) -> &'static str {
        match self {
            Relief::Terrain => "hillshade",
            Relief::Bathymetry => "bathymetry",
        }
    }

    /// The layer its contours are traced into, as lines.
    #[must_use]
    pub fn contours(self) -> &'static str {
        match self {
            Relief::Terrain => "contour",
            Relief::Bathymetry => "isobath",
        }
    }

    /// The source layers it contributes to the tiles.
    #[must_use]
    pub fn layers(self) -> [&'static str; 2] {
        [self.regions(), self.contours()]
    }
}

/// A relief traced into an archive, and the zoom levels its layers are read over.
///
/// Not a second source: the tiles the browser reads carry the traced layers beside the
/// ones rendered from collections, so the relief of a place arrives with its roads, in one
/// request, from one style source. The archive holds the two layers of this relief, laid
/// into each tile as they are, without being decoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Elevation {
    /// The archive the relief was traced into, relative to the map document.
    pub tiles: String,
    /// The lowest zoom level the relief is read at.
    #[serde(default)]
    pub minzoom: u8,
    /// The highest zoom level it is read at; the source's when the map does not say, which
    /// parsing a map fills in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
}

/// An elevation block as it is written, before the map it sits in checks it.
#[derive(Deserialize)]
struct RawElevation {
    tiles: Option<String>,
    #[serde(default)]
    minzoom: u8,
    maxzoom: Option<u8>,
    attribution: Option<String>,
    #[serde(flatten)]
    unknown: Map<String, Json>,
}

/// Where the features of a source layer come from over a range of zoom levels.
///
/// The collection and the condition are declared; the kept attributes are not, because
/// they follow from the layers that read them. Simplification does not follow from
/// anything and stays declared: how much detail a feature can lose before it looks wrong
/// is a judgement about the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawQuery")]
pub struct Query {
    /// The first zoom level this query applies to; the map's by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<u8>,
    /// The first zoom level beyond it; one past the map's by default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<u8>,
    /// The collection to read, by its name in the data directory.
    pub from: String,
    /// A condition, written in the language the style filters in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Expression>,
    /// A simplification tolerance, in tile pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simplify: Option<f64>,
    /// Whether to drop features carrying none of the attributes the style reads at that
    /// zoom, which can only be drawn as nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawable: Option<bool>,
}

/// A query as it is written. Every member is named, so that a misspelled one is refused
/// rather than ignored: a query that silently lost its filter would draw everything.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuery {
    minzoom: Option<u8>,
    maxzoom: Option<u8>,
    from: Option<String>,
    filter: Option<Expression>,
    #[serde(rename = "where")]
    condition: Option<Json>,
    simplify: Option<f64>,
    drawable: Option<bool>,
}

impl TryFrom<RawQuery> for Query {
    type Error = Error;

    fn try_from(raw: RawQuery) -> Result<Self> {
        if raw.condition.is_some() {
            return Err(Error::invalid(
                "A query declares 'where', a condition written as sql, which a renderer \
                 reading collections cannot run. Write it as a 'filter' expression.",
            ));
        }
        let Some(from) = raw.from else {
            return Err(Error::invalid(
                "A query does not say where its features come from: name a collection in \
                 'from'.",
            ));
        };
        Ok(Query {
            minzoom: raw.minzoom,
            maxzoom: raw.maxzoom,
            from,
            filter: raw.filter,
            simplify: raw.simplify,
            drawable: raw.drawable,
        })
    }
}

/// A layer of a map: how it is drawn, and, for one layer per source layer, where its
/// features come from.
///
/// The members are named the way the rest of the document names things, so a layer reads
/// without quotes around half its keys. The style specification writes the source layer as
/// `source-layer`, and the compiler restores that spelling on the way out; the property
/// names inside `layout` and `paint` pass through untouched, because those belong to the
/// specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "RawMapLayer")]
pub struct MapLayer {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<Json>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(
        default,
        rename = "sourceLayer",
        skip_serializing_if = "Option::is_none"
    )]
    pub source_layer: Option<String>,
    #[serde(
        default,
        rename = "sourceQueries",
        skip_serializing_if = "Option::is_none"
    )]
    pub source_queries: Option<Vec<Query>>,
    /// The chain the source layer is generalized through, which only the layer declaring
    /// its queries may declare: the chain is built from the first of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generalize: Option<Generalize>,
    /// The attributes the tiles must carry for this layer that the layer does not draw
    /// with: the identifier a click on a feature is turned into a link with. Named here so
    /// that it is asked for on a layer, and so carried at the zoom levels that layer draws
    /// at, where a reader can reach the feature, and at no others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<Map<String, Json>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minzoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maxzoom: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paint: Option<Map<String, Json>>,
    /// The members this crate does not model, kept so that a layer written against a
    /// later version of the style specification still loads.
    #[serde(flatten)]
    pub extra: Map<String, Json>,
}

/// The hyphenated spellings the style specification uses, which a layer pasted from a
/// style would carry. Ignoring one would leave the layer with no source layer and nothing
/// to draw, quietly, so it is refused.
const HYPHENATED: [(&str, &str); 2] = [
    ("source-layer", "sourceLayer"),
    ("source-queries", "sourceQueries"),
];

#[derive(Deserialize)]
struct RawMapLayer {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    filter: Option<Json>,
    source: Option<String>,
    #[serde(rename = "sourceLayer")]
    source_layer: Option<String>,
    #[serde(rename = "sourceQueries")]
    source_queries: Option<Vec<Query>>,
    generalize: Option<chain::RawGeneralize>,
    #[serde(default)]
    attributes: Vec<String>,
    layout: Option<Map<String, Json>>,
    minzoom: Option<Number>,
    maxzoom: Option<Number>,
    paint: Option<Map<String, Json>>,
    #[serde(flatten)]
    extra: Map<String, Json>,
}

impl TryFrom<RawMapLayer> for MapLayer {
    type Error = Error;

    fn try_from(raw: RawMapLayer) -> Result<Self> {
        for (hyphenated, camel) in HYPHENATED {
            if raw.extra.contains_key(hyphenated) {
                return Err(Error::invalid(format!(
                    "Layer '{}' uses '{hyphenated}'; this format writes it as '{camel}'.",
                    raw.id
                )));
            }
        }
        let generalize = match raw.generalize {
            None => None,
            Some(generalize) => {
                if raw.source_queries.as_ref().is_none_or(Vec::is_empty) {
                    return Err(Error::invalid(format!(
                        "Layer '{}' declares generalize but no query to generalize: the \
                         chain is built from the collection its first query reads, so \
                         generalize belongs on the layer declaring sourceQueries.",
                        raw.id
                    )));
                }
                Some(generalize.resolve(&raw.id)?)
            }
        };
        Ok(MapLayer {
            id: raw.id,
            kind: raw.kind,
            filter: raw.filter,
            source: raw.source,
            source_layer: raw.source_layer,
            source_queries: raw.source_queries,
            generalize,
            attributes: raw.attributes,
            layout: raw.layout,
            minzoom: raw.minzoom,
            maxzoom: raw.maxzoom,
            paint: raw.paint,
            extra: raw.extra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(json: &str) -> String {
        MapSpec::parse(json).unwrap_err().to_string()
    }

    #[test]
    fn fills_in_the_source_defaults() {
        let spec = MapSpec::parse(r#"{"name":"test","layers":[]}"#).unwrap();
        assert_eq!(spec.source.id, "arpentry");
        assert_eq!(spec.source.minzoom, 0);
        assert_eq!(spec.source.maxzoom, 20);
        assert!(!spec.source.feature_ids);
    }

    #[test]
    fn refuses_the_tile_properties_at_the_top_level() {
        let error =
            refusal(r#"{"name":"test","tilejson":"http://localhost/tiles.json","layers":[]}"#);
        assert!(error.contains("source.url"), "{error}");
    }

    #[test]
    fn refuses_the_specification_spelling_of_source_layer() {
        let error = refusal(
            r#"{"name":"test","layers":[{"id":"a","type":"fill","source-layer":"building"}]}"#,
        );
        assert!(error.contains("sourceLayer"), "{error}");
    }

    #[test]
    fn refuses_a_database() {
        for member in [
            r#""database":"jdbc:postgresql://x""#,
            r#""schema":["a.sql"]"#,
        ] {
            let error = refusal(&format!(r#"{{"name":"test",{member},"layers":[]}}"#));
            assert!(error.contains("not from a database"), "{error}");
            assert!(error.contains("'from'"), "{error}");
        }
    }

    #[test]
    fn refuses_a_mark_named_as_the_source() {
        let error = refusal(r#"{"name":"test","marks":["arpentry"],"layers":[]}"#);
        assert!(error.contains("mark 'arpentry'"), "{error}");
    }

    #[test]
    fn reads_a_relief_as_deep_as_the_tiles_go() {
        let spec = MapSpec::parse(
            r#"{"name":"test","source":{"minzoom":0,"maxzoom":16},
                "terrain":{"tiles":"terrain.pmtiles","minzoom":4},
                "bathymetry":{"tiles":"sea-relief.pmtiles","maxzoom":8,"attribution":"GEBCO"},
                "layers":[]}"#,
        )
        .unwrap();
        let terrain = spec.terrain.as_ref().unwrap();
        assert_eq!(terrain.tiles, "terrain.pmtiles");
        assert_eq!((terrain.minzoom, terrain.maxzoom), (4, Some(16)));
        let bathymetry = spec.elevation(Relief::Bathymetry).unwrap();
        assert_eq!(bathymetry.tiles, "sea-relief.pmtiles");
        assert_eq!((bathymetry.minzoom, bathymetry.maxzoom), (0, Some(8)));
    }

    #[test]
    fn refuses_a_relief_that_comes_from_nowhere() {
        let error = refusal(r#"{"name":"test","bathymetry":{"attribution":"GEBCO"},"layers":[]}"#);
        assert!(error.contains("'bathymetry.tiles'"), "{error}");
    }

    #[test]
    fn refuses_a_relief_traced_on_request() {
        for member in [r#""dem":"dem.pmtiles""#, r#""demTileSize":256"#] {
            let error = refusal(&format!(
                r#"{{"name":"test","terrain":{{"tiles":"t.pmtiles",{member}}},"layers":[]}}"#
            ));
            assert!(error.contains("arpentry-relief"), "{error}");
            assert!(error.contains("'terrain.tiles'"), "{error}");
        }
    }

    fn query(json: &str) -> String {
        refusal(&format!(
            r#"{{"name":"test","layers":[{{"id":"a","type":"fill","sourceLayer":"s","sourceQueries":[{json}]}}]}}"#
        ))
    }

    #[test]
    fn refuses_a_query_written_as_sql() {
        let error = query(r#"{"from":"osm.areas","where":"tags ? 'leisure'"}"#);
        assert!(error.contains("'where'"), "{error}");
        assert!(error.contains("'filter'"), "{error}");
    }

    #[test]
    fn refuses_a_query_that_reads_nothing() {
        let error = query(r#"{"minzoom":13}"#);
        assert!(error.contains("'from'"), "{error}");
    }

    #[test]
    fn refuses_a_misspelled_query_member() {
        let error = query(r#"{"from":"osm.areas","filtre":["has","x"]}"#);
        assert!(error.contains("filtre"), "{error}");
    }
}
