//! Drawing a tile from collections, as a map document describes it.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::Arc;

use arpentry_collection::{Collection, FeatureRef, Key, Rect, ValueRef, Zooms};
use arpentry_generalize::simplify;
use arpentry_maplibre::expression::Expression;
use arpentry_maplibre::tileset::{Tileset, TilesetQuery};
use arpentry_maplibre::vectortile::{self, BUFFER, EXTENT, Layer};
use arpentry_pmtiles::{TileCoord, TileId};
use geo::{Coord, Geometry, MultiPolygon};
use rayon::prelude::*;

use crate::map::OpenError;
use crate::properties::{Reads, Stored, check, passes};
use crate::source::{Coverage, TileError, TileSource};
use crate::tile;

/// How much finer the deepest zoom is written than the zooms drawn above it: one doubling
/// for every zoom cut from it, 14 to 20 (`docs/serving.md` §3.D).
///
/// A tile cut from the deepest is a magnification of it and no better, so this is what
/// decides how straight a line is at the zooms nobody stored. Written at the display extent,
/// the deepest zoom's units land four screen pixels apart at zoom 19 and eight at zoom 20,
/// and anything the width of a parking bay comes out of the stretch bumpy.
const REFINEMENT: u32 = 64;

/// The units a tile is written in: how many across it, and how far past its edges it carries.
///
/// Every zoom is written in [`Units::DISPLAY`] but the deepest, which is what the zooms below
/// it are cut from and is written in [`Units::SOURCE`]. The border is the same fraction of the
/// tile in both, so the two carry the same margin and [`buffer`] holds for either.
#[derive(Clone, Copy)]
struct Units {
    extent: u32,
    border: u32,
}

impl Units {
    const DISPLAY: Self = Self {
        extent: EXTENT,
        border: BUFFER,
    };
    const SOURCE: Self = Self {
        extent: EXTENT * REFINEMENT,
        border: BUFFER * REFINEMENT,
    };

    /// What a length given in pixels is in these units.
    fn of_pixels(self, pixels: f64) -> f64 {
        pixels * f64::from(self.extent) / tile::TILE_PIXELS
    }
}

/// Draws tiles from the collections of a data directory, as a map document describes them.
///
/// Everything that can be checked once is checked by [`open`](Self::open): that every
/// filter can be evaluated against a feature, and that every collection a query reads
/// exists, every level of every chain included. After that, drawing a tile cannot fail.
///
/// A tile at `(z, x, y)` is made, for each source layer in the order the document first
/// draws it, like this:
///
/// 1. **Select.** Each query whose zoom range holds `z` asks its collection for what meets
///    the tile's area grown by the tile buffer, at zoom `z`.
/// 2. **Filter.** Features that fail the query's filter, or carry nothing it draws with when
///    the query asks for `drawable`, are dropped.
/// 3. **Project.** Only the tags the document reads at `z` are kept; internal tags, whose
///    key starts with `_`, never are.
/// 4. **Shape.** The geometry moves onto the tile, is clipped to it and its buffer, and is
///    simplified by the query's tolerance; what comes out empty is dropped.
/// 5. **Collect.** A layer is the features of its queries, in query order, and an empty
///    layer is left out.
///
/// Each feature is handled on its own, which is what makes a tile cheap enough to draw on
/// request: whatever looks at several features at once was a recipe.
pub struct Renderer {
    zooms: RangeInclusive<u8>,
    /// For each zoom from the first, the layers drawn at it, in order.
    levels: Vec<Vec<LayerPlan>>,
    feature_ids: bool,
}

struct LayerPlan {
    name: String,
    queries: Vec<Arc<QueryPlan>>,
}

/// A query as a tile asks it. Every tag it names is found among the collection's keys
/// here, once, so that a feature is asked by key and read in one pass: a tile asks the
/// same few tags of every feature it meets.
struct QueryPlan {
    collection: Arc<Collection>,
    /// The filter, and the keys of the properties it reads.
    filter: Option<(Expression, Reads)>,
    /// The simplification tolerance, in pixels. Kept as the document gives it, because what
    /// it is in tile units depends on the extent the tile being drawn is written at.
    tolerance: Option<f64>,
    /// The tags a feature keeps, in the order a tile carries them.
    keep: Vec<String>,
    /// Where each key the collection has stands in `keep`, sorted by key.
    kept: Vec<(Key, usize)>,
    /// The keys one of which a feature must carry to be drawn, sorted. A key the collection
    /// does not have is carried by no feature, and is left out.
    drawable: Option<Vec<Key>>,
}

impl Renderer {
    /// A renderer for the queried source layers of a tileset, reading `data`.
    ///
    /// # Errors
    ///
    /// [`OpenError::Collection`] when a query reads a collection that is missing or cannot
    /// be opened, and [`OpenError::Filter`] when a filter cannot be evaluated per feature.
    pub fn open(tileset: &Tileset, data: &Path) -> Result<Self, OpenError> {
        let first = tileset.minzoom.unwrap_or(0);
        let last = tileset.maxzoom.unwrap_or(first).max(first);
        let mut collections: HashMap<String, Arc<Collection>> = HashMap::new();
        let mut levels: Vec<Vec<LayerPlan>> = (first..=last).map(|_| Vec::new()).collect();

        for layer in &tileset.vector_layers {
            let mut plans = Vec::new();
            for query in &layer.queries {
                plans.push((
                    query,
                    Arc::new(plan(query, &layer.id, data, &mut collections)?),
                ));
            }
            for zoom in first..=last {
                let queries: Vec<Arc<QueryPlan>> = plans
                    .iter()
                    .filter(|(query, _)| query.minzoom <= zoom && zoom < query.maxzoom)
                    .map(|(_, plan)| Arc::clone(plan))
                    .collect();
                if !queries.is_empty() {
                    levels[usize::from(zoom - first)].push(LayerPlan {
                        name: layer.id.clone(),
                        queries,
                    });
                }
            }
        }
        Ok(Self {
            zooms: first..=last,
            levels,
            feature_ids: tileset.feature_ids,
        })
    }

    fn layers(&self, zoom: u8) -> &[LayerPlan] {
        if !self.zooms.contains(&zoom) {
            return &[];
        }
        &self.levels[usize::from(zoom - self.zooms.start())]
    }
}

fn plan(
    query: &TilesetQuery,
    layer: &str,
    data: &Path,
    collections: &mut HashMap<String, Arc<Collection>>,
) -> Result<QueryPlan, OpenError> {
    if let Some(detail) = query.filter.as_ref().and_then(check) {
        return Err(OpenError::Filter {
            layer: layer.to_owned(),
            detail,
        });
    }
    // A collection read by several queries is opened once.
    let collection = if let Some(collection) = collections.get(&query.from) {
        Arc::clone(collection)
    } else {
        let opened =
            Collection::open(&data.join(&query.from)).map_err(|error| OpenError::Collection {
                layer: layer.to_owned(),
                collection: query.from.clone(),
                error,
            })?;
        let opened = Arc::new(opened);
        collections.insert(query.from.clone(), Arc::clone(&opened));
        opened
    };
    let keep: Vec<String> = query
        .attributes
        .iter()
        .filter(|key| !key.starts_with('_'))
        .cloned()
        .collect();
    let mut kept: Vec<(Key, usize)> = keep
        .iter()
        .enumerate()
        .filter_map(|(position, name)| Some((collection.key(name)?, position)))
        .collect();
    kept.sort_unstable();
    let drawable = query.drawable.as_ref().map(|names| {
        let mut keys: Vec<Key> = names
            .iter()
            .filter_map(|name| collection.key(name))
            .collect();
        keys.sort_unstable();
        keys
    });
    Ok(QueryPlan {
        filter: query
            .filter
            .as_ref()
            .map(|filter| (filter.clone(), Reads::of(filter, &collection))),
        collection,
        tolerance: query.simplify,
        keep,
        kept,
        drawable,
    })
}

impl TileSource for Renderer {
    fn tile(&self, coord: TileCoord) -> Result<Option<Vec<u8>>, TileError> {
        let zoom = coord.z();
        let area = tile::area(coord);
        let buffered = tile::grow(area, buffer(zoom));
        let envelope = geo::Rect::new(
            Coord {
                x: area.min[0],
                y: area.min[1],
            },
            Coord {
                x: area.max[0],
                y: area.max[1],
            },
        );
        // The deepest zoom is the one every deeper zoom is cut from, and a cut keeps the
        // precision it finds and makes none, so it is the one written fine.
        let units = if zoom == *self.zooms.end() {
            Units::SOURCE
        } else {
            Units::DISPLAY
        };
        let mut bytes = Vec::new();
        for layer in self.layers(zoom) {
            let mut features = Vec::new();
            for query in &layer.queries {
                for feature in query.collection.query(buffered, Zooms::at(zoom)) {
                    if let Some(drawn) = draw(query, &feature, envelope, self.feature_ids, units) {
                        features.push(drawn);
                    }
                }
            }
            if !features.is_empty() {
                vectortile::encode_layer(
                    &Layer {
                        name: layer.name.clone(),
                        extent: units.extent,
                        features,
                    },
                    &mut bytes,
                );
            }
        }
        Ok((!bytes.is_empty()).then_some(bytes))
    }

    /// The tiles in `area` whose buffered area meets the envelope of a feature some query
    /// reads at the zoom. A superset: the feature may be filtered out, or clipped away.
    /// Only the features near the area are looked at, which the index answers in place,
    /// where a walk over every feature would cost the same for a city as for the world.
    fn coverage(&self, zoom: u8, area: Rect) -> Coverage {
        let mut collections: Vec<&Arc<Collection>> = Vec::new();
        for layer in self.layers(zoom) {
            for query in &layer.queries {
                if !collections
                    .iter()
                    .any(|known| Arc::ptr_eq(known, &query.collection))
                {
                    collections.push(&query.collection);
                }
            }
        }
        let buffer = buffer(zoom);
        // A feature past the edge of the area by less than the buffer still reaches a tile
        // inside it, so the search is the area grown by the buffer. What a feature reaches
        // is then cut to the area, so that a coastline meeting a city does not answer with
        // every tile of the sea.
        let searched = tile::grow(area, buffer);
        let ids = collections
            .par_iter()
            .map(|collection| {
                let mut ids = Vec::new();
                for feature in collection.query(searched, Zooms::at(zoom)) {
                    let reached = tile::grow(feature.envelope(), buffer);
                    let Some(within) = tile::intersection(reached, area) else {
                        continue;
                    };
                    let Some((columns, rows)) = tile::span(within, zoom, 0.0) else {
                        continue;
                    };
                    for x in columns {
                        for y in rows.clone() {
                            if let Some(coord) = TileCoord::new(zoom, x, y) {
                                ids.push(TileId::from(coord).get());
                            }
                        }
                    }
                }
                ids
            })
            .reduce(Vec::new, |mut left, right| {
                left.extend(right);
                left
            });
        Coverage::from_ids(ids)
    }
}

impl std::fmt::Debug for Renderer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Renderer")
            .field("zooms", &self.zooms)
            .finish_non_exhaustive()
    }
}

/// The tile buffer in metres at a zoom: what a tile carries past its edges.
///
/// One answer for both of [`Units`]: the border is the same fraction of the tile at either
/// extent, so the area a query is asked for does not depend on which one a tile is written
/// in, and the deepest zoom selects the features every other zoom does.
fn buffer(zoom: u8) -> f64 {
    tile::width(zoom) * f64::from(BUFFER) / f64::from(EXTENT)
}

/// A feature as a tile carries it, or `None` when the query drops it or nothing of it is
/// left on the tile.
fn draw(
    query: &QueryPlan,
    feature: &FeatureRef<'_>,
    envelope: geo::Rect<f64>,
    feature_ids: bool,
    units: Units,
) -> Option<vectortile::Feature> {
    if let Some((filter, reads)) = &query.filter
        && !passes(filter, &Stored { feature, reads })
    {
        return None;
    }
    if let Some(drawn) = &query.drawable
        && !feature
            .keyed()
            .any(|(key, _)| drawn.binary_search(&key).is_ok())
    {
        return None;
    }
    let on_tile = vectortile::to_tile(&feature.geometry(), envelope, units.extent);
    let clipped = vectortile::clip(&on_tile, units.extent, units.border)?;
    let shaped = match query.tolerance {
        Some(pixels) => simplify(&clipped, units.of_pixels(pixels))?,
        None => clipped,
    };
    let geometry = drawable(shaped)?;
    // The feature's tags once through, each put where `keep` has it: the order a tile
    // carries them in is the document's, not the one they were stored in.
    let mut tags: Vec<(usize, ValueRef<'_>)> = Vec::new();
    for (key, value) in feature.keyed() {
        let from = query.kept.partition_point(|(kept, _)| *kept < key);
        let places = query.kept[from..]
            .iter()
            .take_while(|(kept, _)| *kept == key);
        tags.extend(places.map(|(_, position)| (*position, value)));
    }
    // Stable, so a key stored twice is still read as its first value.
    tags.sort_by_key(|(position, _)| *position);
    tags.dedup_by_key(|(position, _)| *position);
    let tags = tags
        .into_iter()
        .map(|(position, value)| (query.keep[position].clone(), tile_value(value)))
        .collect();
    Some(vectortile::Feature {
        id: feature_ids.then(|| feature.id()),
        tags,
        geometry,
    })
}

/// The geometry without the polygons that rounding to the tile's grid would flatten,
/// which a decoder would read as outlines turned into holes.
pub(crate) fn drawable(geometry: Geometry<f64>) -> Option<Geometry<f64>> {
    match geometry {
        Geometry::Polygon(polygon) => vectortile::drawable(&polygon).then_some(polygon.into()),
        Geometry::MultiPolygon(polygons) => {
            let kept: Vec<_> = polygons.into_iter().filter(vectortile::drawable).collect();
            (!kept.is_empty()).then(|| MultiPolygon::new(kept).into())
        }
        other => Some(other),
    }
}

fn tile_value(value: ValueRef<'_>) -> vectortile::Value {
    match value {
        ValueRef::String(string) => vectortile::Value::String(string.to_owned()),
        ValueRef::Integer(integer) => vectortile::Value::Int(integer),
        ValueRef::Float(float) => vectortile::Value::Double(float),
        ValueRef::Bool(boolean) => vectortile::Value::Bool(boolean),
    }
}
