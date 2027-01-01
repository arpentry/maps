//! Deriving the style and the tileset from a map.
//!
//! Both come from the same list of layers. The style is that list with the extensions
//! dropped and the properties every layer shares filled in; the tileset is the queries
//! those layers declare, with each one keeping the attributes the style reads at that zoom,
//! plus the ones a layer asks to be carried without drawing with them, and no others. That
//! last part is the difference between a tile carrying what is drawn and a tile carrying
//! whatever the collection held.
//!
//! A query is declared over a range of zoom levels, but what the style reads changes
//! within that range: an icon layer that starts at zoom 14 makes its attributes worth
//! carrying from 14 and not before. Each declared range is therefore walked one zoom at a
//! time and split where the demand changes, so the emitted queries follow the style rather
//! than the declaration. A generalized layer splits further, one query per level of its
//! chain, because each level is a collection of its own.
//!
//! Ported from `MapCompiler.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

use std::collections::BTreeMap;

use serde_json::Number;

use super::chain::{Generalize, level};
use super::demand::{Attributes, Demands};
use super::{MapLayer, MapSpec, Query, Relief};
use crate::style::{Style, StyleLayer, StyleSource};
use crate::tileset::{Tileset, TilesetLayer, TilesetQuery};
use crate::{Error, Result};

/// The style described by a map: its tiles as one vector source, each of its marks as an
/// empty GeoJSON source of its own, and its projection and sky as the map wrote them.
///
/// # Errors
///
/// [`Error::Invalid`] if a layer names a source that is not one of the map's marks, or
/// reads a mark through a source layer.
pub fn style(spec: &MapSpec) -> Result<Style> {
    let tiles = &spec.source;
    let floors = floors(spec);
    let mut layers = Vec::with_capacity(spec.layers.len());
    for layer in &spec.layers {
        let source = match (&layer.source, &layer.source_layer) {
            (None, source_layer) => source_layer.as_ref().map(|_| tiles.id.clone()),
            (Some(mark), None) if spec.marks.contains(mark) => Some(mark.clone()),
            (Some(mark), Some(source_layer)) if spec.marks.contains(mark) => {
                return Err(Error::invalid(format!(
                    "The layer '{}' reads the mark '{mark}' through the source layer \
                     '{source_layer}'; a mark is the features the page sets, which have no \
                     source layers.",
                    layer.id
                )));
            }
            // Every other layer reads the one source, so a layer that names another is
            // naming something the style does not have: the terrain used to be a source
            // of its own and now travels in this one.
            (Some(named), _) => {
                return Err(Error::invalid(format!(
                    "The layer '{}' names the source '{named}'; every layer reads the one \
                     source, which the map declares as 'source', or one of the map's 'marks'.",
                    layer.id
                )));
            }
        };
        layers.push(StyleLayer {
            id: layer.id.clone(),
            kind: layer.kind.clone(),
            filter: layer.filter.clone(),
            source,
            source_layer: layer.source_layer.clone(),
            layout: layer.layout.clone(),
            minzoom: minzoom(layer, &floors),
            maxzoom: layer.maxzoom.clone(),
            paint: layer.paint.clone(),
            extra: layer.extra.clone(),
        });
    }
    let marks = spec
        .marks
        .iter()
        .map(|mark| (mark.clone(), StyleSource::empty_geojson()));
    // Members the style keeps without modelling them, as `light` is kept when a style is read.
    let unmodelled = [("projection", &spec.projection), ("sky", &spec.sky)]
        .into_iter()
        .filter_map(|(member, value)| Some((member.to_owned(), value.clone()?)))
        .collect();
    Ok(Style {
        version: 8,
        name: spec.name.clone(),
        center: spec.center.clone(),
        zoom: spec.zoom.clone(),
        sprite: spec.sprite.clone(),
        glyphs: spec.glyphs.clone(),
        sources: std::iter::once((tiles.id.clone(), StyleSource::vector(tiles.url.clone())))
            .chain(marks)
            .collect(),
        layers,
        extra: unmodelled,
        ..Style::default()
    })
}

/// The zoom each source layer's features begin at.
///
/// A layer with no minzoom is built and evaluated at every zoom the map has, including
/// the ones below the first tile that could hold anything it draws: a bucket assembled
/// and a filter run over an empty source layer, per tile, to draw nothing. The answer is
/// already written down -- the queries a source layer is declared with say where its
/// features start, and a layer drawing relief starts where the archive does -- so it is
/// read off them rather than repeated on every layer, where the two would drift.
fn floors(spec: &MapSpec) -> BTreeMap<&str, u8> {
    let traced = traced(spec);
    let mut floors: BTreeMap<&str, u8> = BTreeMap::new();
    for layer in &spec.layers {
        let Some(source_layer) = layer.source_layer.as_deref() else {
            continue;
        };
        let floor = if let Some(block) = find(&traced, source_layer) {
            block.minzoom
        } else if let Some(queries) = &layer.source_queries {
            queries
                .iter()
                .map(|query| query.minzoom.unwrap_or(0))
                .min()
                .unwrap_or(0)
        } else {
            continue;
        };
        floors
            .entry(source_layer)
            .and_modify(|known| *known = (*known).min(floor))
            .or_insert(floor);
    }
    floors
}

/// The zoom a layer starts at, which is the one it names when it names one: starting
/// later than the data does is a cartographic decision. A floor of zero is left off; it
/// is where a layer starts anyway, and writing it down says a decision was made.
fn minzoom(layer: &MapLayer, floors: &BTreeMap<&str, u8>) -> Option<Number> {
    if layer.minzoom.is_some() {
        return layer.minzoom.clone();
    }
    layer
        .source_layer
        .as_deref()
        .and_then(|source_layer| floors.get(source_layer))
        .filter(|floor| **floor != 0)
        .map(|floor| Number::from(*floor))
}

/// The tileset described by a map: every source layer in the order the style first draws
/// it, each with the queries it is made of, and the relief layers last.
///
/// Every query keeps the attributes the style reads at its zooms and names the collection
/// it reads at them: its own `from`, or for a generalized layer the level of its chain at
/// each zoom from the chain's bottom to its top.
///
/// # Errors
///
/// [`Error::Invalid`] if a source layer is declared twice or not at all, a layer drawing a
/// traced relief declares a query, or an expression of the style is not one.
pub fn tileset(spec: &MapSpec) -> Result<Tileset> {
    tileset_to(spec, spec.source.maxzoom)
}

/// The tileset of a map whose tiles are written only through `last`, short of the map's
/// own maxzoom, for a reader that cuts every deeper zoom out of the tiles at `last`.
///
/// Those tiles are compiled for every zoom they are read for, through the map's own
/// maxzoom: what a style layer drawing only deeper reads is carried at `last`, where it is
/// the only place a reader can find it. The zooms above `last` are compiled as
/// [`tileset`] compiles them, and at the map's own maxzoom this is [`tileset`].
///
/// # Errors
///
/// As [`tileset`].
pub fn tileset_to(spec: &MapSpec, last: u8) -> Result<Tileset> {
    let style = style(spec)?;
    let source = &spec.source;
    let (minzoom, ceiling) = (source.minzoom, source.maxzoom);
    let maxzoom = last.min(ceiling).max(minzoom);
    // The demand of every source layer, at every zoom the tileset covers. Computed once:
    // every query below consults it.
    let demands = Demands::prepare(&style, &carried(spec))?;
    let demand: Vec<BTreeMap<String, Attributes>> = (minzoom..=maxzoom)
        .map(|zoom| {
            if zoom == maxzoom {
                demands.over(zoom..=ceiling.max(zoom))
            } else {
                demands.at(zoom)
            }
        })
        .collect();
    let at = |zoom: u8, id: &str| demand[usize::from(zoom - minzoom)].get(id);

    let mut layers = Vec::new();
    for (id, declaring) in declarations(spec)? {
        let declared = declaring.source_queries.as_deref().unwrap_or_default();
        // The chain is built from the first query's collection, whichever query reads it.
        let chain = declaring
            .generalize
            .as_ref()
            .zip(declared.first())
            .map(|(generalize, first)| (first.from.as_str(), generalize));
        let mut compiled = Vec::new();
        let mut fields = BTreeMap::new();
        for query in declared {
            compiled.extend(compile(
                &id,
                query,
                chain,
                &at,
                (minzoom, maxzoom),
                &mut fields,
            ));
        }
        let floor = compiled.iter().map(|query| query.minzoom).min();
        let ceiling = compiled.iter().map(|query| query.maxzoom).max();
        if let (Some(floor), Some(ceiling)) = (floor, ceiling) {
            layers.push(TilesetLayer {
                id,
                fields,
                minzoom: Some(floor),
                maxzoom: Some(ceiling),
                queries: compiled,
                ..TilesetLayer::default()
            });
        }
    }
    layers.extend(traced_layers(spec, maxzoom, &at));

    Ok(Tileset {
        name: spec.name.clone(),
        attribution: attribution(spec),
        bounds: source.bounds.clone().unwrap_or_default(),
        center: center(spec),
        minzoom: Some(minzoom),
        maxzoom: Some(maxzoom),
        tiles: source.tiles.clone(),
        feature_ids: source.feature_ids,
        vector_layers: layers,
        ..Tileset::default()
    })
}

/// The layers the relief contributes to the tiles: read from an archive rather than
/// queried, so they carry no query, and described here because the tileset describes the
/// tiles.
///
/// Each is described over the zooms a layer of the style draws it at, within those its
/// block is read over, and the tiles carry it over those zooms only. An archive is traced
/// at every zoom it can be, the contours from the first, and what it holds below the
/// first zoom anything draws is bytes a reader downloads to throw away; how far down the
/// map draws a layer is the style's to say, so it is read off the style rather than
/// repeated to the tracer. A traced layer nothing draws is left out, for the same reason
/// and because a tileset that advertised it would be describing tiles by what could be in
/// them.
fn traced_layers<'a>(
    spec: &MapSpec,
    last: u8,
    at: &dyn Fn(u8, &str) -> Option<&'a Attributes>,
) -> Vec<TilesetLayer> {
    let mut layers = Vec::new();
    for (id, block) in traced(spec) {
        let read = block.minzoom.max(spec.source.minzoom)..=block.maxzoom.min(last);
        let drawn: Vec<(u8, &Attributes)> = read
            .filter_map(|zoom| at(zoom, id).map(|attributes| (zoom, attributes)))
            .collect();
        let (Some(&(minzoom, _)), Some(&(maxzoom, _))) = (drawn.first(), drawn.last()) else {
            continue;
        };
        let fields = drawn
            .iter()
            .flat_map(|(_, attributes)| attributes.keys())
            .map(|key| (key.clone(), "String".to_owned()))
            .collect();
        layers.push(TilesetLayer {
            id: id.to_owned(),
            fields,
            minzoom: Some(minzoom),
            maxzoom: Some(maxzoom),
            ..TilesetLayer::default()
        });
    }
    layers
}

/// A block of relief the map declares, reduced to what deriving the style and the tileset
/// needs of it: over which zoom levels it is read.
#[derive(Debug, Clone, Copy)]
struct Traced {
    minzoom: u8,
    maxzoom: u8,
}

/// The traced blocks the map declares, keyed by the source layer each one produces, in
/// the order the reliefs are declared.
fn traced(spec: &MapSpec) -> Vec<(&'static str, Traced)> {
    let mut traced = Vec::new();
    for relief in Relief::ALL {
        let Some(elevation) = spec.elevation(relief) else {
            continue;
        };
        let block = Traced {
            minzoom: elevation.minzoom,
            maxzoom: elevation.maxzoom.unwrap_or(spec.source.maxzoom),
        };
        for id in relief.layers() {
            traced.push((id, block));
        }
    }
    traced
}

fn find(traced: &[(&'static str, Traced)], id: &str) -> Option<Traced> {
    traced
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, block)| *block)
}

/// What the tiles are attributed to: the data the queries answer with, and each relief
/// the map reads, when it has any. They travel in one source, so they are credited
/// together.
fn attribution(spec: &MapSpec) -> Option<String> {
    let elevations = Relief::ALL.iter().map(|relief| {
        spec.elevation(*relief)
            .and_then(|elevation| elevation.attribution.as_deref())
    });
    let mut credits: Vec<&str> = Vec::new();
    for credit in std::iter::once(spec.source.attribution.as_deref())
        .chain(elevations)
        .flatten()
        .filter(|credit| !credit.trim().is_empty())
    {
        if !credits.contains(&credit) {
            credits.push(credit);
        }
    }
    (!credits.is_empty()).then(|| credits.join(" "))
}

/// The attributes each layer asks the tiles to carry without drawing with them, keyed by
/// layer id.
fn carried(spec: &MapSpec) -> BTreeMap<String, Vec<String>> {
    spec.layers
        .iter()
        .filter(|layer| !layer.attributes.is_empty())
        .map(|layer| (layer.id.clone(), layer.attributes.clone()))
        .collect()
}

/// The layer declaring each source layer's queries, keyed in the order the source layers
/// are first painted.
///
/// A source layer feeds several style layers, so exactly one of them declares where the
/// features come from. Declaring it twice would be two answers to one question, and not
/// declaring it at all would leave a layer with nothing to draw, so both are refused
/// rather than resolved.
fn declarations(spec: &MapSpec) -> Result<Vec<(String, &MapLayer)>> {
    let traced = traced(spec);
    let mut order: Vec<&str> = Vec::new();
    let mut declared: BTreeMap<&str, &MapLayer> = BTreeMap::new();
    for layer in &spec.layers {
        let Some(id) = layer.source_layer.as_deref() else {
            continue;
        };
        // A layer drawing relief draws a source layer that is traced rather than queried,
        // so it neither declares a query nor leaves one owing.
        if find(&traced, id).is_some() {
            if layer.source_queries.is_some() {
                return Err(Error::invalid(format!(
                    "The layer '{}' draws the source layer '{id}', which is traced from \
                     elevation, so it cannot declare sourceQueries.",
                    layer.id
                )));
            }
            continue;
        }
        if !order.contains(&id) {
            order.push(id);
        }
        if layer.source_queries.is_none() {
            continue;
        }
        if let Some(by) = declared.get(id) {
            return Err(Error::invalid(format!(
                "The source layer '{id}' is declared twice, by '{}' and by '{}'. \
                 Exactly one layer names where a source layer comes from.",
                by.id, layer.id
            )));
        }
        declared.insert(id, layer);
    }
    order
        .into_iter()
        .map(|id| match declared.get(id) {
            Some(layer) => Ok((id.to_owned(), *layer)),
            None => Err(Error::invalid(format!(
                "No layer says where the source layer '{id}' comes from. \
                 Add sourceQueries to one of the layers that reads it."
            ))),
        })
        .collect()
}

/// Splits one declared query at the zoom levels where what it reads or what the style
/// reads of it changes, and drops the levels where the style reads nothing at all.
fn compile<'a>(
    id: &str,
    query: &Query,
    chain: Option<(&str, &Generalize)>,
    at: &dyn Fn(u8, &str) -> Option<&'a Attributes>,
    (minzoom, maxzoom): (u8, u8),
    fields: &mut BTreeMap<String, String>,
) -> Vec<TilesetQuery> {
    let from = query.minzoom.unwrap_or(minzoom).max(minzoom);
    let to = query.maxzoom.unwrap_or(maxzoom + 1).min(maxzoom + 1);
    let mut queries: Vec<TilesetQuery> = Vec::new();
    // The demand of the last zoom a query was emitted for, so that the next zoom can tell
    // whether it continues that query or starts another.
    let mut previous: Option<&Attributes> = None;
    for zoom in from..to {
        let Some(attributes) = at(zoom, id) else {
            previous = None;
            continue;
        };
        for key in attributes.keys() {
            fields.insert(key.clone(), "String".to_owned());
        }
        let collection = match chain {
            Some((source, generalize)) if generalize.levels().contains(&zoom) => {
                level(source, zoom)
            }
            _ => query.from.clone(),
        };
        let continues = previous.is_some_and(|previous| same(previous, attributes));
        previous = Some(attributes);
        if let Some(last) = queries.last_mut()
            && continues
            && last.maxzoom == zoom
            && last.from == collection
        {
            last.maxzoom = zoom + 1;
            continue;
        }
        queries.push(TilesetQuery {
            minzoom: zoom,
            maxzoom: zoom + 1,
            from: collection,
            filter: query.filter.clone(),
            simplify: query.simplify,
            attributes: attributes.keys().iter().cloned().collect(),
            drawable: drawable(query, attributes),
        });
    }
    queries
}

/// Whether two zoom levels keep the same attributes, and so can share a query. What a
/// query says of the demand is the attributes it keeps and, where the query asks for it,
/// which of them something is drawn with; two levels differing only in the values an
/// attribute is compared against keep the same thing and are not worth splitting apart.
fn same(left: &Attributes, right: &Attributes) -> bool {
    left.keys() == right.keys() && left.carried() == right.carried()
}

/// A feature carrying none of the attributes the style draws with at this zoom cannot
/// match any of its filters, so it can only be drawn as nothing. Asking for it costs a
/// feature in the tile and bytes on the wire, and the set of attributes to test is the
/// same one already derived for the projection, less the ones carried for a reader: an
/// identifier every feature has would otherwise admit every feature and leave nothing for
/// this to drop. A style that draws with no attribute draws every feature alike, so there
/// is nothing to test.
fn drawable(query: &Query, attributes: &Attributes) -> Option<Vec<String>> {
    if query.drawable != Some(true) {
        return None;
    }
    let drawn = attributes.drawn();
    (!drawn.is_empty()).then(|| drawn.into_iter().collect())
}

/// A tileset centre carries the zoom as a third element, where a style centre holds two.
fn center(spec: &MapSpec) -> Vec<f64> {
    let Some(center) = &spec.center else {
        return Vec::new();
    };
    let mut center: Vec<f64> = center.iter().filter_map(Number::as_f64).collect();
    if let Some(zoom) = spec.zoom.as_ref().and_then(Number::as_f64) {
        center.push(zoom);
    }
    center
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::expression::Expression;

    /// The queries that produce the building source layer, as one layer declares them.
    const BUILDING_SOURCE: &str =
        r#""sourceQueries":[{"minzoom":13,"maxzoom":20,"from":"osm.areas"}]"#;

    fn spec(layers: &str) -> MapSpec {
        spec_with(layers, false)
    }

    fn spec_with(layers: &str, feature_ids: bool) -> MapSpec {
        MapSpec::parse(&format!(
            r#"{{"name":"test","source":{{"minzoom":0,"maxzoom":16,"featureIds":{feature_ids}}},"layers":[{layers}]}}"#
        ))
        .unwrap()
    }

    /// A fill layer on a source layer, with whatever extra members the test needs.
    fn layer(id: &str, source: &str, members: &str) -> String {
        let members = if members.is_empty() {
            String::new()
        } else {
            format!(",{members}")
        };
        format!(r#"{{"id":"{id}","type":"fill","sourceLayer":"{source}"{members}}}"#)
    }

    fn building(members: &str) -> String {
        let members = if members.is_empty() {
            String::new()
        } else {
            format!(",{members}")
        };
        layer(
            "a",
            "building",
            &format!(r#"{BUILDING_SOURCE},"filter":["has","building"]{members}"#),
        )
    }

    fn queries(tileset: &Tileset, id: &str) -> Vec<TilesetQuery> {
        tileset.layer(id).unwrap().queries.clone()
    }

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn keeps_only_the_attributes_the_style_reads() {
        let queries = queries(&tileset(&spec(&building(""))).unwrap(), "building");
        assert_eq!(
            queries,
            [TilesetQuery {
                minzoom: 13,
                maxzoom: 17,
                from: "osm.areas".to_owned(),
                filter: None,
                simplify: None,
                attributes: strings(&["building"]),
                drawable: None,
            }]
        );
    }

    #[test]
    fn splits_a_query_where_the_demand_changes() {
        let queries = queries(
            &tileset(&spec(&format!(
                r#"{},{{"id":"b","type":"symbol","sourceLayer":"building","minzoom":15,"layout":{{"text-field":["get","addr:housenumber"]}}}}"#,
                building("")
            )))
            .unwrap(),
            "building",
        );
        assert_eq!(queries.len(), 2);
        assert_eq!((queries[0].minzoom, queries[0].maxzoom), (13, 15));
        assert_eq!(queries[0].attributes, strings(&["building"]));
        assert_eq!((queries[1].minzoom, queries[1].maxzoom), (15, 17));
        assert_eq!(
            queries[1].attributes,
            strings(&["addr:housenumber", "building"])
        );
    }

    #[test]
    fn the_deepest_written_zoom_carries_what_the_zooms_cut_from_it_read() {
        let spec = spec(&format!(
            r#"{},{{"id":"b","type":"symbol","sourceLayer":"building","minzoom":15,"layout":{{"text-field":["get","addr:housenumber"]}}}}"#,
            building("")
        ));
        let cut = tileset_to(&spec, 14).unwrap();
        assert_eq!(cut.maxzoom, Some(14));
        let queries = queries(&cut, "building");
        assert_eq!(queries.len(), 2);
        assert_eq!((queries[0].minzoom, queries[0].maxzoom), (13, 14));
        assert_eq!(queries[0].attributes, strings(&["building"]));
        assert_eq!((queries[1].minzoom, queries[1].maxzoom), (14, 15));
        assert_eq!(
            queries[1].attributes,
            strings(&["addr:housenumber", "building"]),
            "what b reads from 15 is carried at 14, the zoom 15 is cut from"
        );
        assert_eq!(
            tileset_to(&spec, spec.source.maxzoom).unwrap(),
            tileset(&spec).unwrap()
        );
    }

    #[test]
    fn drops_the_zoom_levels_where_nothing_is_drawn() {
        let queries = queries(
            &tileset(&spec(&building("\"minzoom\":14"))).unwrap(),
            "building",
        );
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].minzoom, 14, "no layer draws building below 14");
    }

    #[test]
    fn keeps_the_declared_filter_and_simplification() {
        let spec = spec(&layer(
            "a",
            "leisure",
            r#""sourceQueries":[{"minzoom":13,"from":"osm.areas","filter":["has","leisure"],"simplify":0.5}],"filter":["has","leisure"]"#,
        ));
        let query = &queries(&tileset(&spec).unwrap(), "leisure")[0];
        assert_eq!(
            query.filter,
            Some(Expression::Has("leisure".to_owned())),
            "the query's filter, not the layer's"
        );
        assert_eq!(query.simplify, Some(0.5));
    }

    #[test]
    fn keeps_no_attributes_when_the_style_reads_none() {
        let spec = spec(&layer(
            "a",
            "ocean",
            r##""sourceQueries":[{"minzoom":0,"maxzoom":10,"from":"ocean"}],"paint":{"fill-color":"#00f"}"##,
        ));
        let queries = queries(&tileset(&spec).unwrap(), "ocean");
        assert_eq!((queries[0].minzoom, queries[0].maxzoom), (0, 10));
        assert!(queries[0].attributes.is_empty());
    }

    #[test]
    fn carries_the_attributes_a_layer_asks_for() {
        let queries = queries(
            &tileset(&spec(&building(r#""attributes":["osm_id"]"#))).unwrap(),
            "building",
        );
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].attributes, strings(&["building", "osm_id"]));
    }

    #[test]
    fn carries_an_attribute_only_where_the_layer_asking_for_it_draws() {
        let queries = queries(
            &tileset(&spec(&format!(
                "{},{}",
                building(""),
                layer(
                    "b",
                    "building",
                    r##""minzoom":15,"attributes":["osm_id"],"paint":{"fill-color":"#000"}"##
                )
            )))
            .unwrap(),
            "building",
        );
        assert_eq!(queries.len(), 2);
        assert!(!queries[0].attributes.contains(&"osm_id".to_owned()));
        assert_eq!(queries[1].minzoom, 15);
        assert!(queries[1].attributes.contains(&"osm_id".to_owned()));
    }

    #[test]
    fn does_not_admit_a_feature_by_an_attribute_nothing_draws_with() {
        let spec = spec(&layer(
            "a",
            "point",
            r#""sourceQueries":[{"minzoom":13,"from":"point.node","drawable":true}],"attributes":["osm_id"],"filter":["has","amenity"]"#,
        ));
        let query = &queries(&tileset(&spec).unwrap(), "point")[0];
        assert_eq!(query.attributes, strings(&["amenity", "osm_id"]));
        assert_eq!(query.drawable, Some(strings(&["amenity"])));
    }

    #[test]
    fn tests_nothing_when_the_style_draws_with_no_attribute() {
        let spec = spec(&layer(
            "a",
            "water",
            r#""sourceQueries":[{"minzoom":0,"from":"water","drawable":true}]"#,
        ));
        assert_eq!(queries(&tileset(&spec).unwrap(), "water")[0].drawable, None);
    }

    #[test]
    fn publishes_the_derived_attributes_as_fields() {
        let tileset = tileset(&spec(&building(""))).unwrap();
        let fields: Vec<&String> = tileset.layer("building").unwrap().fields.keys().collect();
        assert_eq!(fields, ["building"]);
    }

    #[test]
    fn carries_feature_identifiers_only_when_asked() {
        assert!(!tileset(&spec(&building(""))).unwrap().feature_ids);
        assert!(
            tileset(&spec_with(&building(""), true))
                .unwrap()
                .feature_ids
        );
    }

    #[test]
    fn keeps_the_source_layers_in_the_order_they_are_first_drawn() {
        let spec = spec(&format!(
            "{},{},{}",
            layer(
                "w",
                "water",
                r#""sourceQueries":[{"from":"water"}],"filter":["has","water"]"#
            ),
            building(""),
            layer("w2", "water", r#""filter":["has","natural"]"#)
        ));
        let ids: Vec<String> = tileset(&spec)
            .unwrap()
            .vector_layers
            .into_iter()
            .map(|layer| layer.id)
            .collect();
        assert_eq!(ids, ["water", "building"]);
    }

    #[test]
    fn fills_in_the_source_every_layer_reads() {
        let style = style(&spec(&building(""))).unwrap();
        assert_eq!(style.layers[0].source.as_deref(), Some("arpentry"));
        assert_eq!(style.sources.keys().collect::<Vec<_>>(), ["arpentry"]);
        assert_eq!(style.version, 8);
    }

    #[test]
    fn starts_a_layer_where_the_features_it_reads_begin() {
        let style = style(&spec(&format!(
            "{},{}",
            building(""),
            layer("b", "building", "")
        )))
        .unwrap();
        assert_eq!(style.layers[0].minzoom, Some(Number::from(13)));
        assert_eq!(style.layers[1].minzoom, Some(Number::from(13)));
    }

    #[test]
    fn keeps_the_zoom_a_layer_names_for_itself() {
        let style = style(&spec(&building("\"minzoom\":16"))).unwrap();
        assert_eq!(style.layers[0].minzoom, Some(Number::from(16)));
    }

    #[test]
    fn leaves_a_layer_reading_no_source_layer_alone() {
        let style = style(&spec(&format!(
            "{},{{\"id\":\"b\",\"type\":\"background\"}}",
            building("")
        )))
        .unwrap();
        assert_eq!(style.layers[1].minzoom, None);
        assert_eq!(style.layers[1].source, None);
    }

    #[test]
    fn drops_the_tileset_extensions_from_the_style() {
        let json = serde_json::to_string(&style(&spec(&building(""))).unwrap()).unwrap();
        assert!(
            !json.contains("sourceQueries"),
            "the renderer has no use for the queries"
        );
        assert!(json.contains("\"source-layer\":\"building\""));
    }

    #[test]
    fn refuses_a_source_layer_declared_twice() {
        let spec = spec(&format!(
            "{},{}",
            building(""),
            layer("b", "building", BUILDING_SOURCE)
        ));
        let error = tileset(&spec).unwrap_err().to_string();
        assert!(error.contains("declared twice"), "{error}");
        assert!(error.contains("'a'") && error.contains("'b'"));
    }

    #[test]
    fn refuses_a_source_layer_no_layer_declares() {
        let spec = spec(&layer("a", "building", r#""filter":["has","building"]"#));
        let error = tileset(&spec).unwrap_err().to_string();
        assert!(error.contains("No layer says where"), "{error}");
    }

    /// A map that reads terrain, drawing its shading.
    fn terrain(layers: &str) -> MapSpec {
        MapSpec::parse(&format!(
            r#"{{"name":"test","source":{{"minzoom":0,"maxzoom":16,"attribution":"OSM"}},
                "terrain":{{"tiles":"terrain.pmtiles","minzoom":4,"attribution":"Mapterhorn"}},
                "layers":[{layers}]}}"#
        ))
        .unwrap()
    }

    const HILLSHADE: &str = r#"{"id":"h","type":"fill","sourceLayer":"hillshade","paint":{"fill-color":["get","level"]}}"#;

    #[test]
    fn merges_the_terrain_into_the_one_source() {
        let style = style(&terrain(&format!("{},{HILLSHADE}", building("")))).unwrap();
        assert_eq!(style.sources.keys().collect::<Vec<_>>(), ["arpentry"]);
        for layer in &style.layers {
            assert_eq!(layer.source.as_deref(), Some("arpentry"));
        }
    }

    #[test]
    fn starts_a_terrain_layer_where_the_archive_starts() {
        let style = style(&terrain(&format!("{},{HILLSHADE}", building("")))).unwrap();
        assert_eq!(style.layers[1].minzoom, Some(Number::from(4)));
    }

    #[test]
    fn describes_the_traced_layers_in_the_tileset() {
        let tileset = tileset(&terrain(&format!("{},{HILLSHADE}", building("")))).unwrap();
        let hillshade = tileset.layer("hillshade").unwrap();
        assert!(hillshade.queries.is_empty());
        assert_eq!(hillshade.fields.keys().collect::<Vec<_>>(), ["level"]);
        assert_eq!((hillshade.minzoom, hillshade.maxzoom), (Some(4), Some(16)));
        // A traced layer nothing draws is not advertised.
        assert!(tileset.layer("contour").is_none());
        assert_eq!(tileset.attribution.as_deref(), Some("OSM Mapterhorn"));
    }

    #[test]
    fn carries_a_traced_layer_from_the_zoom_it_is_first_drawn() {
        // The archive is read from 4, the contours drawn from 12 and labelled from 13:
        // the tiles carry them from 12, as deep as the map goes.
        let contours = r##"{"id":"c","type":"line","sourceLayer":"contour","minzoom":12,"paint":{"line-color":"#000"}},{"id":"l","type":"symbol","sourceLayer":"contour","minzoom":13,"layout":{"text-field":["get","level"]}}"##;
        let carried = tileset(&terrain(&format!("{},{contours}", building("")))).unwrap();
        let contour = carried.layer("contour").unwrap();
        assert_eq!((contour.minzoom, contour.maxzoom), (Some(12), Some(16)));
        assert_eq!(contour.fields.keys().collect::<Vec<_>>(), ["level"]);
        // A layer drawn from above where the archive is read starts where it is read.
        let early = r##"{"id":"c","type":"line","sourceLayer":"contour","minzoom":2,"paint":{"line-color":"#000"}}"##;
        let carried = tileset(&terrain(&format!("{},{early}", building("")))).unwrap();
        assert_eq!(carried.layer("contour").unwrap().minzoom, Some(4));
    }

    #[test]
    fn refuses_a_query_on_a_traced_layer() {
        let spec = terrain(&format!(
            r#"{},{{"id":"h","type":"fill","sourceLayer":"hillshade","sourceQueries":[{{"from":"hillshade"}}]}}"#,
            building("")
        ));
        let error = tileset(&spec).unwrap_err().to_string();
        assert!(error.contains("traced from elevation"), "{error}");
    }

    #[test]
    fn refuses_a_layer_that_names_a_source() {
        let spec = terrain(&format!(
            r#"{},{{"id":"h","type":"fill","source":"terrain","sourceLayer":"hillshade"}}"#,
            building("")
        ));
        let error = style(&spec).unwrap_err().to_string();
        assert!(
            error.contains("every layer reads the one source"),
            "{error}"
        );
    }

    /// A map that marks what the page chose, and draws it.
    fn marked(layers: &str) -> MapSpec {
        MapSpec::parse(&format!(
            r#"{{"name":"test","marks":["chosen"],"layers":[{},{layers}]}}"#,
            building("")
        ))
        .unwrap()
    }

    #[test]
    fn draws_a_mark_from_an_empty_source_of_its_own() {
        let spec = marked(r#"{"id":"c","type":"circle","source":"chosen"}"#);
        let style = style(&spec).unwrap();
        assert_eq!(
            style.sources.keys().collect::<Vec<_>>(),
            ["arpentry", "chosen"]
        );
        let chosen = &style.sources["chosen"];
        assert_eq!(chosen.kind, "geojson");
        assert_eq!(chosen.extra["data"]["features"], serde_json::json!([]));
        assert_eq!(style.layers[1].source.as_deref(), Some("chosen"));
        assert_eq!(style.layers[1].minzoom, None);
        // The tiles know nothing of it.
        let ids: Vec<String> = tileset(&spec)
            .unwrap()
            .vector_layers
            .into_iter()
            .map(|layer| layer.id)
            .collect();
        assert_eq!(ids, ["building"]);
    }

    #[test]
    fn writes_the_projection_and_the_sky_as_the_map_wrote_them() {
        let projection = serde_json::json!({
            "type": ["interpolate", ["linear"], ["zoom"], 5, "vertical-perspective", 6, "mercator"]
        });
        let sky = serde_json::json!({"atmosphere-blend": 1});
        let spec = MapSpec::parse(&format!(
            r#"{{"name":"test","projection":{projection},"sky":{sky},"layers":[{}]}}"#,
            building("")
        ))
        .unwrap();
        let style = style(&spec).unwrap();
        assert_eq!(style.extra["projection"], projection);
        assert_eq!(style.extra["sky"], sky);
        let json = serde_json::to_value(&style).unwrap();
        assert_eq!(json["projection"], projection);
    }

    #[test]
    fn writes_no_projection_for_a_map_that_declares_none() {
        let style = style(&spec(&building(""))).unwrap();
        assert!(style.extra.is_empty(), "{:?}", style.extra);
    }

    #[test]
    fn refuses_a_mark_read_through_a_source_layer() {
        let spec = marked(r#"{"id":"c","type":"circle","source":"chosen","sourceLayer":"point"}"#);
        let error = style(&spec).unwrap_err().to_string();
        assert!(error.contains("no source layers"), "{error}");
    }

    #[test]
    fn reads_a_chain_level_at_each_zoom_of_the_chain() {
        let spec = spec(&layer(
            "a",
            "leisure",
            r#""sourceQueries":[{"minzoom":0,"maxzoom":20,"from":"leisure","filter":["has","leisure"]}],"filter":["has","leisure"],"generalize":{"by":"leisure","values":["park"],"top":10,"bottom":8}"#,
        ));
        let queries = queries(&tileset(&spec).unwrap(), "leisure");
        let reads: Vec<(u8, u8, &str)> = queries
            .iter()
            .map(|query| (query.minzoom, query.maxzoom, query.from.as_str()))
            .collect();
        assert_eq!(
            reads,
            [
                (0, 8, "leisure"),
                (8, 9, "leisure.z8"),
                (9, 10, "leisure.z9"),
                (10, 11, "leisure.z10"),
                (11, 17, "leisure"),
            ]
        );
        assert!(queries.iter().all(|query| query.filter.is_some()));
    }

    #[test]
    fn reads_the_chain_of_the_first_query_from_every_query() {
        let spec = spec(&layer(
            "a",
            "waterway",
            r#""sourceQueries":[{"minzoom":6,"maxzoom":10,"from":"waterway","filter":["==",["get","waterway"],"river"]},{"minzoom":10,"from":"osm.lines","filter":["has","waterway"]}],"filter":["has","waterway"],"generalize":{"kind":"lines","by":"waterway"}"#,
        ));
        let reads: Vec<(u8, String)> = queries(&tileset(&spec).unwrap(), "waterway")
            .into_iter()
            .map(|query| (query.minzoom, query.from))
            .collect();
        assert_eq!(reads[0], (6, "waterway.z6".to_owned()));
        assert_eq!(reads[4], (10, "waterway.z10".to_owned()));
        assert_eq!(reads[6], (12, "waterway.z12".to_owned()));
        assert_eq!(reads[7], (13, "osm.lines".to_owned()));
        assert_eq!(reads.len(), 8);
    }
}
