//! Generalization chains: a series of whole recipes, one per zoom level, each reading the
//! level above it.
//!
//! A chain over the collection `S` has a level per zoom from `bottom` to `top`. Level `z`
//! reads `S.z<z+1>`, or `S` itself at the top, and writes `S.z<z>`, whose features are
//! drawn at `[z, z + 1)`. Each level reads one that has already been reduced, so the work
//! stays about the same all the way down.
//!
//! Every length in the parameters is in pixels at the level's zoom, and every area in
//! square pixels. The tolerance of a level therefore halves with each level up, so the
//! displacement accumulated down to level `z` stays under twice that level's tolerance.
//!
//! An area level does what the PostGIS materialized views of the Baremaps basemap do, in the
//! same order: simplify, dilate, unite, erode, simplify again. The order is the point.
//! Simplifying first lets the dilation work on a coarse ring, so the union has few edges
//! and its corners are the shape's, not a jog's; and whatever the simplifier thinned, the
//! dilation heals before the second pass, which runs on offset curves that are already
//! coarse and has little left to move. Simplifying only after the buffer, at whatever
//! share of the tolerance, does all the moving on a ribbon and pinches it.

use std::collections::BTreeMap;
use std::sync::Arc;

use arpentry_collection::{Feature, Value, Zooms, snap};
use arpentry_generalize::{
    area, collapse_parallel, label_point, merge_areas_with, merge_lines, repair, short_strokes,
    simplify, simplify_preserving, strokes, too_short,
};
use arpentry_index::{RTree, Rect};
use arpentry_maplibre::map::{Chain, ChainKind, Corners, Flow, MapSpec, level};
use geo::line_measures::{Euclidean, Length};
use geo::{BoundingRect, Contains, Geometry, LineString, MultiPolygon, Polygon};
use rayon::prelude::*;

use crate::properties::{Owned, passes};
use crate::recipes::{Collected, Partition, Recipes};
use crate::tile;

/// Changed whenever what an area level computes from its parameters changes, so that every
/// area chain is rebuilt by the version that follows.
const AREAS: &str = "chains/7";

/// The same for a line level. Apart from the areas', so that a change to how lines are
/// generalized leaves the area chains, the slowest thing a derive builds, as they are.
const LINES: &str = "chains/8";

/// The same for what a level says of the attributes a chain keeps. Only a chain that keeps
/// any is rebuilt by it.
const KEPT: &str = "keep/2";

/// How much less an area level erodes than it dilated, in pixels.
///
/// The erosion takes back what the dilation gave from both sides of a shape, and a shape
/// that went in thin -- a river drawn as an area, the neck where two fields were joined --
/// would come back thinner still, or in pieces. Eroding a tenth of a pixel less leaves every
/// shape swollen by that much on each side, so nothing leaves a level narrower than a fifth
/// of a pixel: a hairline at the level's own zoom, and one the next level's dilation heals
/// again. The figure is the one the PostGIS pipeline uses, a dilation of 1.1 pixels against
/// an erosion of one.
const SWELL: f64 = 0.1;

/// How far past its tile a level built a tile at a time gathers its areas, in pixels at the
/// level's zoom. What a level does to a place depends on what lies within the dilation and
/// the two simplifications of it, some three pixels; with this much around a tile, what is
/// kept of its answer, the tile itself, is what the whole collection would have given, to
/// the pixel a simplification may move an edge by.
const AROUND: f64 = 8.0;

/// The whole recipes of every chain a map declares, one per level.
///
/// A level's version is a hash of its chain's parameters, so editing a `generalize` block
/// rebuilds that chain and nothing else.
///
/// # Errors
///
/// When a layer declares `generalize` without a query to build it from, which parsing the
/// map already refuses.
pub fn chains(spec: &MapSpec) -> Result<Recipes, arpentry_maplibre::Error> {
    let mut recipes = Recipes::new();
    for chain in arpentry_maplibre::map::chains(spec)? {
        add(&mut recipes, chain);
    }
    Ok(recipes)
}

fn add(recipes: &mut Recipes, chain: Chain) {
    let version = version(&chain);
    let chain = Arc::new(chain);
    let generalize = &chain.generalize;
    for zoom in generalize.levels() {
        let input = if zoom == generalize.top {
            chain.source.clone()
        } else {
            level(&chain.source, zoom + 1)
        };
        let step = Level {
            chain: Arc::clone(&chain),
            zoom,
            input: input.clone(),
        };
        let name = level(&chain.source, zoom);
        if let Some(up) = generalize.piecewise {
            // A tile at a time, for a chain that says its collection is too large to hold
            // and its shapes may be cut: the planet's land cover, 123 million areas, took
            // more than the 600 GB it was stopped at as one level. The tiles are large and
            // each is built with what lies around it, so an edge between two classes is
            // where the whole collection would have put it, within a pixel.
            let partition = Partition {
                zoom: zoom.saturating_sub(up),
                buffer: AROUND / f64::from(1_u32 << up.min(zoom)),
            };
            recipes.partition(&name, &[&input], partition, &version, move |mut batch| {
                step.areas(batch.take(&step.input))
            });
            continue;
        }
        // Over the whole collection rather than tile by tile: fusing neighbours and joining
        // lines depend on what is around a shape, and a tile's neighbourhood stops at its
        // buffer. Run tile by tile, the same shape would be merged with the lake beside it
        // in one tile and left a bare ribbon in the next, and the two answers would meet
        // down the edge between them.
        recipes.whole(&name, &[&input], &version, move |collected| {
            step.run(collected)
        });
    }
}

/// A hash of a chain's parameters and of the algorithm, as sixteen hex digits. FNV-1a over
/// the parameters as JSON: stable across runs and machines, which a hasher keyed at random
/// is not.
fn version(chain: &Chain) -> String {
    let parameters = serde_json::to_string(chain).unwrap_or_default();
    let algorithm = match chain.generalize.kind {
        ChainKind::Areas => AREAS,
        ChainKind::Lines => LINES,
    };
    let kept = if chain.generalize.keep.is_empty() {
        ""
    } else {
        KEPT
    };
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in algorithm
        .bytes()
        .chain(parameters.bytes())
        .chain(kept.bytes())
    {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// One level of a chain.
struct Level {
    chain: Arc<Chain>,
    zoom: u8,
    input: String,
}

/// A line as a level draws it, joined and simplified, with what its parts agree on of the
/// kept attributes.
type Drawn = (LineString<f64>, Vec<Option<Value>>);

/// A feature that entered a level: the value it is merged by, what it says of the kept
/// attributes, and its geometry.
struct Part {
    value: Value,
    keep: Vec<Option<Value>>,
    geometry: Geometry<f64>,
}

impl Level {
    fn run(&self, mut collected: Collected) -> Vec<Feature> {
        let features = collected.take(&self.input);
        match self.chain.generalize.kind {
            ChainKind::Areas => self.areas(features),
            ChainKind::Lines => self.lines(features),
        }
    }

    fn is_top(&self) -> bool {
        self.zoom == self.chain.generalize.top
    }

    /// The features that enter this level, grouped by the value they are merged by.
    fn groups(
        &self,
        features: Vec<Feature>,
        admits: impl Fn(&Feature, &str) -> bool + Sync,
    ) -> BTreeMap<String, Vec<Part>> {
        let generalize = &self.chain.generalize;
        // Whether a feature enters and what it carries is its own business, decided on
        // every core; the groups are then filled in the features' order, as one thread
        // would fill them.
        let entered: Vec<(String, Part)> = features
            .into_par_iter()
            .filter_map(|feature| {
                let value = feature.get(&generalize.by)?;
                let key = text(value);
                let refused = self.is_top()
                    && generalize
                        .filter
                        .as_ref()
                        .is_some_and(|filter| !passes(filter, &Owned(&feature)));
                if refused || !admits(&feature, &key) {
                    return None;
                }
                let part = Part {
                    value: value.clone(),
                    keep: generalize
                        .keep
                        .iter()
                        .map(|key| feature.get(key).cloned())
                        .collect(),
                    geometry: feature.geometry,
                };
                Some((key, part))
            })
            .collect();
        let mut groups: BTreeMap<String, Vec<Part>> = BTreeMap::new();
        for (key, part) in entered {
            groups.entry(key).or_default().push(part);
        }
        groups
    }

    /// Level `z` of an area chain:
    ///
    /// 1. Keeps the areas whose value is admitted at `z` and whose area is at least the
    ///    threshold. Nothing is dropped after this: what a level makes small, the level
    ///    below drops when it reads it, and until then it is drawn.
    /// 2. Where the level merges, simplifies each area by `tolerance`, groups them by value,
    ///    dilates by `gap`, unites each group and erodes back by `gap` less the [`SWELL`].
    /// 3. Simplifies each result by `tolerance`, against itself: a section is flattened only
    ///    when the segment replacing it runs into no other, so a ring cannot be straightened
    ///    across itself or across the ring beside it.
    /// 4. Tags each result with `by`, and with the `keep` attributes its parts agree on.
    fn areas(&self, features: Vec<Feature>) -> Vec<Feature> {
        let generalize = &self.chain.generalize;
        let pixel = tile::pixel(self.zoom);
        let merging = self.zoom >= generalize.merge_down_to;
        let threshold = pixel
            * pixel
            * if merging {
                generalize.min_area
            } else {
                generalize.min_area_unmerged
            };
        let tolerance = generalize.tolerance * pixel;
        let groups = self.groups(features, |feature, value| {
            let polygonal = matches!(
                feature.geometry,
                Geometry::Polygon(_) | Geometry::MultiPolygon(_)
            );
            polygonal && generalize.admits(value, self.zoom) && area(&feature.geometry) >= threshold
        });

        // Every group, and every shape within one, is its own work: the groups run side by
        // side, and so do the simplifications before and after a group's merge, which are
        // per shape. The merge itself spreads over the cores on its own. What comes out is
        // in group order, then in the order the merge gave, the same from one run to the
        // next.
        let groups: Vec<Vec<Part>> = groups.into_values().collect();
        let output: Vec<Vec<Feature>> = groups
            .into_par_iter()
            .map(|parts| {
                let value = parts[0].value.clone();
                let shapes: Vec<(Geometry<f64>, Vec<Option<Value>>)> = if merging {
                    let polygons = parts
                        .par_iter()
                        .flat_map_iter(|part| {
                            polygons(&simplify_preserving(&part.geometry, tolerance))
                        })
                        .collect();
                    let grow = generalize.gap * pixel;
                    let shrink = (generalize.gap - SWELL).max(0.0) * pixel;
                    let merged =
                        merge_areas_with(polygons, grow, shrink, corners(generalize.corners)).0;
                    let agreed = self.agreement_of_areas(&parts, &merged);
                    merged
                        .into_iter()
                        .map(Geometry::Polygon)
                        .zip(agreed)
                        .collect()
                } else {
                    parts
                        .into_iter()
                        .map(|part| (part.geometry, part.keep))
                        .collect()
                };
                shapes
                    .into_par_iter()
                    .filter_map(|(shape, keep)| {
                        let simplified = simplify_preserving(&shape, tolerance);
                        // Storing the shape moves it onto the grid, which can still bring a
                        // ring simplification left a hair clear of itself into contact; a
                        // renderer draws that as a fan of slivers. So the shape is made
                        // valid on the coordinates that will be stored.
                        let mut settled =
                            repair(&snap(&MultiPolygon::new(polygons(&simplified)))).0;
                        let shape = match settled.len() {
                            0 => return None,
                            1 => Geometry::Polygon(settled.remove(0)),
                            _ => Geometry::MultiPolygon(MultiPolygon::new(settled)),
                        };
                        Some(self.feature(shape, &value, keep))
                    })
                    .collect()
            })
            .collect();
        output.into_iter().flatten().collect()
    }

    /// Level `z` of a line chain:
    ///
    /// 1. Keeps the lines whose value is admitted at `z`.
    /// 2. Joins the lines that share a value and meet end to end. Where the level is drawn
    ///    as a network, instead draws once what runs beside a longer line of its value, and
    ///    follows the lines of a value through the places where they meet: see [`network`].
    /// 3. Simplifies by `tolerance`.
    /// 4. Drops what is shorter than `min_length`, unless it joins two other lines of the
    ///    level, whatever their values: a road stops at every junction and wherever its
    ///    value changes, and the short stretches between are what make it one road. Ends
    ///    within `tolerance` of one another meet: simplifying may have moved either that
    ///    far, and nothing closer than that is told apart at this level. Where the level is
    ///    drawn as a network, what is measured is the stroke a line is on, whatever the
    ///    values along it, so that a road of many short stretches of two classes stands or
    ///    falls whole.
    /// 5. Tags as an area chain does.
    fn lines(&self, features: Vec<Feature>) -> Vec<Feature> {
        let generalize = &self.chain.generalize;
        let pixel = tile::pixel(self.zoom);
        let tolerance = generalize.tolerance * pixel;
        let shortest = generalize.min_length.at(self.zoom) * pixel;
        let groups = self.groups(features, |feature, value| {
            matches!(
                feature.geometry,
                Geometry::LineString(_) | Geometry::MultiLineString(_)
            ) && generalize.admits(value, self.zoom)
        });

        // As for areas: groups side by side, and the simplification of each merged line
        // on its own, in group order and then the merge's.
        let groups: Vec<Vec<Part>> = groups.into_values().collect();
        let simplified: Vec<(Value, Vec<Drawn>)> = groups
            .into_par_iter()
            .map(|parts| {
                // Each line as it came, with what its part says.
                let (lines, kept) = parts
                    .iter()
                    .flat_map(|part| {
                        lines(&part.geometry)
                            .into_iter()
                            .map(|line| (line, part.keep.clone()))
                    })
                    .unzip::<_, _, Vec<_>, Vec<_>>();
                let (merged, agreed) = if generalize.collapses(self.zoom) {
                    // Not merged first: the strokes join what meets, and joining exactly
                    // coinciding ends first would join two that a third, a step of the grid
                    // away, should have kept apart.
                    network(&lines, &kept, tolerance, flow(generalize.flow))
                } else {
                    merge_lines(&lines)
                        .into_iter()
                        .map(|(line, members)| {
                            let kept = members.iter().map(|member| &kept[*member]);
                            (line, agree(kept, generalize.keep.len()))
                        })
                        .unzip()
                };
                let drawn = merged
                    .into_par_iter()
                    .zip(agreed)
                    .filter_map(|(line, keep)| match simplify(&line.into(), tolerance)? {
                        Geometry::LineString(line) => Some((line, keep)),
                        _ => None,
                    })
                    .collect();
                (parts[0].value.clone(), drawn)
            })
            .collect();

        // Among the lines of every group at once: what a short line joins is as often a
        // line of another value as one of its own.
        let mut values = Vec::new();
        let mut lines = Vec::new();
        let mut tags = Vec::new();
        for (value, drawn) in simplified {
            for (line, keep) in drawn {
                lines.push(line);
                tags.push((values.len(), keep));
            }
            values.push(value);
        }
        let too_short = if generalize.collapses(self.zoom) {
            short_strokes(&lines, shortest, tolerance, flow(generalize.flow))
        } else {
            too_short(&lines, shortest, tolerance)
        };
        lines
            .into_par_iter()
            .zip(tags)
            .zip(too_short)
            .filter(|(_, too_short)| !too_short)
            .map(|((line, (value, keep)), _)| self.feature(line.into(), &values[value], keep))
            .collect()
    }

    fn feature(&self, geometry: Geometry<f64>, value: &Value, keep: Vec<Option<Value>>) -> Feature {
        let generalize = &self.chain.generalize;
        let mut feature = Feature::new(geometry)
            .with_zooms(Zooms::at(self.zoom))
            .with(&generalize.by, value.clone());
        for (key, value) in generalize.keep.iter().zip(keep) {
            feature = feature.with(key, value);
        }
        feature
    }

    /// For each merged polygon, the kept attributes every part inside it agrees on. A piece
    /// of a part is inside the polygon that holds its label point; merging only grows what it
    /// merges, so every piece that survived lies in exactly one.
    fn agreement_of_areas(
        &self,
        parts: &[Part],
        merged: &[Polygon<f64>],
    ) -> Vec<Vec<Option<Value>>> {
        if self.chain.generalize.keep.is_empty() {
            return vec![Vec::new(); merged.len()];
        }
        let mut index = RTree::new();
        for (position, polygon) in merged.iter().enumerate() {
            if let Some(bounds) = polygon.bounding_rect() {
                index.insert(
                    Rect::new(
                        [bounds.min().x, bounds.min().y],
                        [bounds.max().x, bounds.max().y],
                    ),
                    position,
                );
            }
        }
        let mut members: Vec<Vec<usize>> = vec![Vec::new(); merged.len()];
        for (part, piece) in parts
            .iter()
            .enumerate()
            .flat_map(|(part, of)| polygons(&of.geometry).into_iter().map(move |p| (part, p)))
        {
            let Some(point) = label_point(&piece.into()) else {
                continue;
            };
            let holder = index
                .search(Rect::point([point.x(), point.y()]))
                .map(|(_, position)| *position)
                .find(|position| merged[*position].contains(&point));
            if let Some(holder) = holder {
                members[holder].push(part);
            }
        }
        let width = self.chain.generalize.keep.len();
        members
            .iter()
            .map(|members| agree(members.iter().map(|part| &parts[*part].keep), width))
            .collect()
    }
}

/// How a chain's levels turn corners, as the geometry knows it.
fn corners(corners: Corners) -> arpentry_generalize::Corners {
    match corners {
        Corners::Mitred => arpentry_generalize::Corners::Mitred,
        Corners::Bevelled => arpentry_generalize::Corners::Bevelled,
    }
}

/// How the lines of a chain run, as the geometry knows it.
fn flow(flow: Flow) -> arpentry_generalize::Flow {
    match flow {
        Flow::Either => arpentry_generalize::Flow::Either,
        Flow::Downstream => arpentry_generalize::Flow::Downstream,
    }
}

/// The value of each of `width` kept attributes where every one of `kept` agrees on it, and
/// none elsewhere.
fn agree<'a>(
    mut kept: impl Iterator<Item = &'a Vec<Option<Value>>>,
    width: usize,
) -> Vec<Option<Value>> {
    let Some(first) = kept.next() else {
        return vec![None; width];
    };
    let mut agreed = first.clone();
    for other in kept {
        for (value, theirs) in agreed.iter_mut().zip(other) {
            if value.as_ref() != theirs.as_ref() {
                *value = None;
            }
        }
    }
    agreed
}

/// The lines of one value drawn as a network at a level, each with the kept attributes its
/// parts agree on, from the lines a level reads and what each says of them.
///
/// Two lines running side by side within `near` are one line drawn twice -- the two
/// carriageways of a road, the arms of a river round an island -- so the longer is drawn
/// and the other only where it leaves it. Then the lines, and what is left of them, are
/// followed through the places where they meet, as they run (see [`strokes`]), and
/// across a gap no wider than `near`: a gap that close is no gap at this level, and the
/// pieces the collapse leaves end within that of the line they were beside.
fn network(
    lines: &[LineString<f64>],
    agreed: &[Vec<Option<Value>>],
    near: f64,
    flow: arpentry_generalize::Flow,
) -> (Vec<LineString<f64>>, Vec<Vec<Option<Value>>>) {
    let width = agreed.first().map_or(0, Vec::len);
    let mut order: Vec<usize> = (0..lines.len()).collect();
    let lengths: Vec<f64> = lines.iter().map(|line| Euclidean.length(line)).collect();
    order.sort_by(|a, b| lengths[*b].total_cmp(&lengths[*a]));
    let longest_first: Vec<LineString<f64>> =
        order.iter().map(|index| lines[*index].clone()).collect();
    let mut pieces = Vec::new();
    let mut owners = Vec::new();
    for (position, left) in collapse_parallel(&longest_first, near)
        .into_iter()
        .enumerate()
    {
        for piece in left {
            pieces.push(piece);
            owners.push(order[position]);
        }
    }
    strokes(&pieces, near, flow)
        .into_iter()
        .map(|(line, members)| {
            let kept = agree(members.iter().map(|member| &agreed[owners[*member]]), width);
            (line, kept)
        })
        .unzip()
}

/// A value as the text the chain groups by, and compares with `values` and `minzoom`.
fn text(value: &Value) -> String {
    match value {
        Value::String(string) => string.clone(),
        Value::Integer(integer) => integer.to_string(),
        Value::Float(float) => float.to_string(),
        Value::Bool(boolean) => boolean.to_string(),
    }
}

fn polygons(geometry: &Geometry<f64>) -> Vec<Polygon<f64>> {
    match geometry {
        Geometry::Polygon(polygon) => vec![polygon.clone()],
        Geometry::MultiPolygon(polygons) => polygons.0.clone(),
        _ => Vec::new(),
    }
}

fn lines(geometry: &Geometry<f64>) -> Vec<LineString<f64>> {
    match geometry {
        Geometry::LineString(line) => vec![line.clone()],
        Geometry::MultiLineString(lines) => lines.0.clone(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use geo::{line_string, polygon};

    use super::*;

    fn spec(generalize: &str) -> MapSpec {
        MapSpec::parse(&format!(
            r#"{{"layers":[{{"id":"l","type":"fill","sourceLayer":"landuse",
                "sourceQueries":[{{"minzoom":1,"from":"landuse"}}],
                "generalize":{generalize}}}]}}"#
        ))
        .unwrap()
    }

    #[test]
    fn a_chain_is_a_recipe_per_level_each_reading_the_one_above() {
        let recipes = chains(&spec(r#"{"by":"landuse","top":12,"bottom":10}"#)).unwrap();
        let names: Vec<&str> = recipes.names().collect();
        assert_eq!(names, ["landuse.z10", "landuse.z11", "landuse.z12"]);
        let inputs: Vec<&str> = recipes.list.iter().map(|r| r.inputs[0].as_str()).collect();
        assert_eq!(inputs, ["landuse.z11", "landuse.z12", "landuse"]);
    }

    /// A chain that says so is built a tile at a time, and one that does not keeps the
    /// version it had before a chain could say so: nothing built is built again.
    #[test]
    fn a_piecewise_chain_is_a_partition_per_level() {
        let whole = chains(&spec(r#"{"by":"landuse","top":12,"bottom":12}"#)).unwrap();
        let pieces = chains(&spec(
            r#"{"by":"landuse","top":12,"bottom":12,"piecewise":3}"#,
        ))
        .unwrap();
        assert!(matches!(
            whole.list[0].shape,
            crate::recipes::Shape::Whole(_)
        ));
        let crate::recipes::Shape::Partition { partition, .. } = &pieces.list[0].shape else {
            panic!("a partition")
        };
        assert_eq!(partition.zoom, 9);
        assert!((partition.buffer - 1.0).abs() < 1e-9);
        assert_ne!(whole.list[0].version, pieces.list[0].version);
        // The parameters a version is a hash of say nothing of pieces unless a chain does.
        let parameters = |spec: &MapSpec| {
            serde_json::to_string(&arpentry_maplibre::map::chains(spec).unwrap()[0]).unwrap()
        };
        assert!(!parameters(&spec(r#"{"by":"landuse"}"#)).contains("piecewise"));
    }

    #[test]
    fn the_version_follows_the_parameters() {
        let version = |generalize: &str| chains(&spec(generalize)).unwrap().list[0].version.clone();
        let a = version(r#"{"by":"landuse","top":12,"bottom":10}"#);
        assert_eq!(a, version(r#"{"by":"landuse","top":12,"bottom":10}"#));
        assert_ne!(
            a,
            version(r#"{"by":"landuse","top":12,"bottom":10,"gap":2}"#)
        );
    }

    fn level_at(zoom: u8, spec: &MapSpec) -> Level {
        Level {
            chain: Arc::new(arpentry_maplibre::map::chains(spec).unwrap().remove(0)),
            zoom,
            input: "natural".to_owned(),
        }
    }

    fn rectangle(wide: f64, high: f64) -> Feature {
        let shape =
            polygon![(x: 0.0, y: 0.0), (x: wide, y: 0.0), (x: wide, y: high), (x: 0.0, y: high)];
        Feature::new(shape.into()).with("natural", Value::from("water"))
    }

    /// A merging level erodes a tenth of a pixel less than it dilated, so a shape the
    /// simplifier leaves alone comes out a [`SWELL`] wider on every side.
    #[test]
    fn a_merging_level_swells_every_shape_by_a_tenth_of_a_pixel() {
        let spec = spec(r#"{"by":"natural","top":12,"bottom":12}"#);
        let swell = SWELL * tile::pixel(12);
        let drawn = level_at(12, &spec).areas(vec![rectangle(1000.0, 1000.0)]);
        assert_eq!(drawn.len(), 1);
        let bounds = drawn[0].geometry.bounding_rect().unwrap();
        assert!((bounds.min().x + swell).abs() < 0.01 && (bounds.min().y + swell).abs() < 0.01);
        assert!(
            (bounds.max().x - 1000.0 - swell).abs() < 0.01
                && (bounds.max().y - 1000.0 - swell).abs() < 0.01
        );
        // To within what snapping the corners to the storage grid moves the area by.
        let side = 1000.0 + 2.0 * swell;
        assert!((area(&drawn[0].geometry) - side * side).abs() < 1e-4 * side * side);
    }

    /// What the [`SWELL`] is for, at the scale it matters: at zoom 12 a pixel is 19.1 metres,
    /// and a river drawn as an area five metres wide is a quarter of one. The simplifier
    /// draws such a ribbon as a wedge, as the reference does, since a tolerance wider than
    /// the ribbon lets a bank reach the other; but the level never drops it, and it leaves
    /// a fifth of a pixel wider at its widest than it went in, so it is drawn at the zoom
    /// the level is drawn at.
    #[test]
    fn a_thin_ribbon_survives_a_merging_level() {
        let spec = spec(r#"{"by":"natural","top":12,"bottom":12}"#);
        let (long, wide) = (4000.0, 5.0);
        let drawn = level_at(12, &spec).areas(vec![rectangle(long, wide)]);
        assert_eq!(drawn.len(), 1);
        let bounds = drawn[0].geometry.bounding_rect().unwrap();
        let widest = bounds.max().y - bounds.min().y;
        let expected = wide + 2.0 * SWELL * tile::pixel(12);
        assert!(
            (widest - expected).abs() < 0.01,
            "the ribbon came out {widest} m wide, not {expected}"
        );
        assert!(
            area(&drawn[0].geometry) > 0.4 * expected * long,
            "and no thinner than a wedge: {}",
            area(&drawn[0].geometry)
        );
    }

    /// A level drops nothing after it has merged: a shape the erosion made small is drawn
    /// at this level and dropped by the one below, as the reference pipeline does.
    #[test]
    fn what_a_level_makes_small_is_kept_for_the_level_below_to_drop() {
        let spec = spec(r#"{"by":"natural","top":12,"bottom":11}"#);
        let pixel = tile::pixel(12);
        // Just over the threshold of zoom 12, and well under that of zoom 11.
        let side = (33.0f64 * pixel * pixel).sqrt();
        let at_12 = level_at(12, &spec).areas(vec![rectangle(side, side)]);
        assert_eq!(at_12.len(), 1);
        let at_11 = level_at(11, &spec).areas(at_12);
        assert!(at_11.is_empty());
    }

    /// An area chain names the lowest level of a value as a line chain does: from there
    /// down it is not drawn, however large, and the levels below, which read it, never
    /// see it.
    #[test]
    fn an_area_level_leaves_out_a_value_below_its_minzoom() {
        let spec = spec(r#"{"by":"landuse","top":6,"bottom":4,"minzoom":{"farmland":6}}"#);
        let side = 100.0 * tile::pixel(4);
        let field = |kind: &str, at: f64| {
            let shape = polygon![
                (x: at, y: 0.0), (x: at + side, y: 0.0), (x: at + side, y: side), (x: at, y: side)
            ];
            Feature::new(shape.into()).with("landuse", Value::from(kind))
        };
        let kinds = |drawn: &[Feature]| -> Vec<String> {
            drawn
                .iter()
                .map(|feature| text(feature.get("landuse").unwrap()))
                .collect()
        };
        let at_6 =
            level_at(6, &spec).areas(vec![field("forest", 0.0), field("farmland", 2.0 * side)]);
        assert_eq!(kinds(&at_6), ["farmland", "forest"]);
        let at_5 = level_at(5, &spec).areas(at_6);
        assert_eq!(kinds(&at_5), ["forest"]);
        assert_eq!(kinds(&level_at(4, &spec).areas(at_5)), ["forest"]);
    }

    fn road(kind: &str, from: f64, to: f64) -> Feature {
        Feature::new(line_string![(x: from, y: 0.0), (x: to, y: 0.0)].into())
            .with("highway", Value::from(kind))
    }

    /// A road that changes value for a stretch too short to draw is still one road: the
    /// stretch joins the lines either side of it, which are of another value and so were
    /// never joined to it, and dropping it would leave the road in two. The same stretch
    /// where the road ends joins nothing, and goes.
    #[test]
    fn a_line_level_keeps_a_short_line_that_joins_two_others() {
        let spec = spec(r#"{"by":"highway","kind":"lines","top":12,"bottom":12}"#);
        let level = level_at(12, &spec);
        let pixel = tile::pixel(12);
        // The shortest line kept for itself is two pixels long, and ends within a pixel of
        // one another meet.
        let (long, short) = (100.0 * pixel, 1.5 * pixel);
        let kinds = |drawn: Vec<Feature>| -> Vec<String> {
            drawn
                .iter()
                .map(|feature| text(feature.get("highway").unwrap()))
                .collect()
        };

        let through = vec![
            road("trunk", 0.0, long),
            road("motorway", long, long + short),
            road("trunk", long + short, 2.0 * long),
        ];
        assert_eq!(kinds(level.lines(through)), ["motorway", "trunk", "trunk"]);

        let ending = vec![
            road("trunk", 0.0, long),
            road("motorway", long, long + short),
        ];
        assert_eq!(kinds(level.lines(ending)), ["trunk"]);
    }

    /// A level drawn as a network draws a motorway's two carriageways once, runs it on
    /// through an interchange where a branch leaves it, and judges a road by the length of
    /// the route it is on: the stretch of trunk road and the motorway beyond it are kept with
    /// the motorway they continue, though each is shorter than the shortest line kept, and
    /// the branch, as short and leading nowhere, goes.
    #[test]
    fn a_network_level_draws_a_road_once_and_whole() {
        let spec = spec(
            r#"{"by":"highway","kind":"lines","top":8,"bottom":8,"collapse_up_to":8,
                "min_length":30}"#,
        );
        let level = level_at(8, &spec);
        let pixel = tile::pixel(8);
        let carriageway = |kind: &str, from: f64, to: f64, side: f64| {
            let y = side * 0.2 * pixel;
            Feature::new(line_string![(x: from * pixel, y: y), (x: to * pixel, y: y)].into())
                .with("highway", Value::from(kind))
        };
        let branch = Feature::new(
            line_string![(x: 20.0 * pixel, y: 0.0), (x: 30.0 * pixel, y: 10.0 * pixel)].into(),
        )
        .with("highway", Value::from("motorway"));
        let drawn = level.lines(vec![
            // Two carriageways of motorway, the first cut at an interchange at 20 pixels.
            carriageway("motorway", 0.0, 20.0, 1.0),
            carriageway("motorway", 20.0, 40.0, 1.0),
            carriageway("motorway", 40.0, 0.0, -1.0),
            branch,
            // Then a trunk road and motorway again, each shorter than 30 pixels.
            carriageway("trunk", 40.0, 60.0, 1.0),
            carriageway("motorway", 60.0, 80.0, 1.0),
        ]);
        let mut kinds: Vec<(String, f64)> = drawn
            .iter()
            .map(|feature| {
                let length = arpentry_generalize::length(&feature.geometry) / pixel;
                (text(feature.get("highway").unwrap()), length.round())
            })
            .collect();
        kinds.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        assert_eq!(
            kinds,
            [
                ("motorway".to_owned(), 20.0),
                ("motorway".to_owned(), 40.0),
                ("trunk".to_owned(), 20.0),
            ],
            "one line for the motorway through the interchange, the trunk road, and the \
             motorway beyond it"
        );
    }

    /// What each drawn line or area kept of `name`, sorted.
    fn kept(drawn: &[Feature]) -> Vec<Option<String>> {
        let mut names: Vec<Option<String>> = drawn
            .iter()
            .map(|feature| feature.get("name").map(text))
            .collect();
        names.sort();
        names
    }

    /// Two roads that leave a junction along the same street, one mapped over the other,
    /// are two lines, and each keeps its own name.
    #[test]
    fn lines_sharing_a_segment_each_keep_what_their_own_parts_agree_on() {
        let spec = spec(r#"{"by":"highway","kind":"lines","top":12,"bottom":12,"keep":["name"]}"#);
        let side = 100.0 * tile::pixel(12);
        let road = |name: &str, x: f64, y: f64| {
            let line = line_string![(x: 0.0, y: 0.0), (x: side, y: 0.0), (x: x, y: y)];
            Feature::new(line.into())
                .with("highway", Value::from("trunk"))
                .with("name", Value::from(name))
        };
        let third = Feature::new(line_string![(x: 0.0, y: 0.0), (x: -side, y: 0.0)].into())
            .with("highway", Value::from("trunk"))
            .with("name", Value::from("c"));
        let drawn = level_at(12, &spec).lines(vec![
            road("a", 2.0 * side, side),
            road("b", 2.0 * side, -side),
            third,
        ]);
        let name = |name: &str| Some(name.to_owned());
        assert_eq!(kept(&drawn), [name("a"), name("b"), name("c")]);
    }

    /// An area in several pieces is a part of every shape its pieces are merged into, not
    /// only of the one that took its largest.
    #[test]
    fn every_piece_of_an_area_keeps_what_the_area_says() {
        let spec = spec(r#"{"by":"natural","top":12,"bottom":12,"keep":["name"]}"#);
        let square = |x: f64, side: f64| polygon![(x: x, y: 0.0), (x: x + side, y: 0.0), (x: x + side, y: side), (x: x, y: side)];
        let lakes = MultiPolygon::new(vec![square(0.0, 2000.0), square(50_000.0, 1000.0)]);
        let lakes = Feature::new(lakes.into())
            .with("natural", Value::from("water"))
            .with("name", Value::from("Twin Lakes"));
        let drawn = level_at(12, &spec).areas(vec![lakes]);
        let name = Some("Twin Lakes".to_owned());
        assert_eq!(kept(&drawn), [name.clone(), name]);
    }

    #[test]
    fn keeps_only_what_every_part_agrees_on() {
        let kept = |name: &str| vec![Some(Value::from(name)), Some(Value::from("x"))];
        let (a, b) = (kept("a"), kept("b"));
        assert_eq!(agree([&a, &a].into_iter(), 2), a);
        assert_eq!(
            agree([&a, &b].into_iter(), 2),
            [None, Some(Value::from("x"))]
        );
        assert_eq!(agree(std::iter::empty(), 2), [None, None]);
    }
}
