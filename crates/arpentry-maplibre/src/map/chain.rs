//! Generalization chains: how a source layer is thinned out as the map zooms away.
//!
//! A layer that declares `generalize` says which of its values are worth showing once the
//! map zooms away, and how much detail they may lose. Everything else about the chain
//! follows from that: that a collection exists per zoom level, what it is called, and that
//! each one reads the level above it. Those are the engine's bookkeeping; this module is
//! only the document's side of it, the parameters and the names.
//!
//! Every length here is in pixels, and every area in square pixels, at the zoom of the
//! level they apply to: a tile is 512 pixels wide, so a pixel halves in size with each
//! level down and a parameter means the same thing on screen at every level.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};

use super::MapSpec;
use crate::expression::Expression;
use crate::{Error, Result};

/// The collection a chain writes one of its levels to.
///
/// The single place a level is named: the tileset compiler points a query at it and the
/// engine that builds the chain writes to it, so the two cannot disagree.
#[must_use]
pub fn level(source: &str, zoom: u8) -> String {
    format!("{source}.z{zoom}")
}

/// A chain a map declares: the collection it is built from, and how.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Chain {
    /// The collection the top level reads: the `from` of the declaring layer's first query.
    pub source: String,
    pub generalize: Generalize,
}

/// The chains a map declares, one per layer declaring `generalize`, in layer order.
///
/// # Errors
///
/// [`Error::Invalid`] if a layer declares `generalize` but no query to build it from, which
/// parsing a map already refuses.
pub fn chains(spec: &MapSpec) -> Result<Vec<Chain>> {
    spec.layers
        .iter()
        .filter_map(|layer| Some((layer, layer.generalize.as_ref()?)))
        .map(|(layer, generalize)| {
            let source = layer
                .source_queries
                .as_ref()
                .and_then(|queries| queries.first())
                .map(|query| query.from.clone())
                .ok_or_else(|| {
                    Error::invalid(format!(
                        "Layer '{}' declares generalize but no query to generalize.",
                        layer.id
                    ))
                })?;
            Ok(Chain {
                source,
                generalize: generalize.clone(),
            })
        })
        .collect()
}

/// What a chain merges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChainKind {
    /// Neighbouring areas sharing a value are merged into regions.
    #[default]
    Areas,
    /// Lines sharing a value are joined where they meet end to end.
    Lines,
}

/// The parameters of a chain, with every default filled in.
///
/// Level `z` of a chain over `S` is the collection [`level`]`(S, z)`, holding features of
/// zoom range `[z, z + 1)` and read by the queries of the layer at zoom `z`, for every
/// level from `bottom` to `top`. Above `top` the queries read `S` itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Generalize {
    /// The attribute neighbours must share to be merged.
    pub by: String,
    /// The values of `by` that enter the chain; empty admits every value.
    pub values: Vec<String>,
    pub kind: ChainKind,
    /// The highest level; 12 by default.
    pub top: u8,
    /// The lowest level; 1 by default.
    pub bottom: u8,
    /// The lowest level that merges areas; 4 by default. Below it a merge would span a
    /// continent, so shapes are only simplified.
    pub merge_down_to: u8,
    /// How far areas are dilated to find their neighbours, in pixels; 1.1 by default.
    pub gap: f64,
    /// How far simplification may move an edge or a line, in pixels; 1 by default.
    pub tolerance: f64,
    /// The smallest area kept on a level that merges, in square pixels; 32 by default.
    pub min_area: f64,
    /// The smallest area kept on a level that does not merge, in square pixels; 16 by
    /// default.
    pub min_area_unmerged: f64,
    /// The attributes a merged shape keeps where every part agrees on them.
    pub keep: Vec<String>,
    /// The lowest level each value appears on; a value not named here appears down to
    /// `bottom`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub minzoom: BTreeMap<String, u8>,
    /// The shortest line kept for its own sake, in pixels; 2 by default. A shorter one is
    /// kept while it joins two other lines of its level.
    pub min_length: Pixels,
    /// For lines, the highest level drawn as a network: there and below, a line running
    /// within `tolerance` beside another of its value is drawn once, and lines of a value
    /// are followed through the junctions they run straight through. None by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collapse_up_to: Option<u8>,
    /// For lines drawn as a network, which way they run; either way by default.
    #[serde(skip_serializing_if = "Flow::is_either")]
    pub flow: Flow,
    /// A condition a feature must also satisfy to enter the chain at its top level.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filter: Option<Expression>,
    /// For areas too many to hold at once: how many zooms above a level the tiles are that
    /// it is built on, a tile at a time, each with what lies around it. None by default,
    /// and a level is then built whole. A shape is cut where it crosses from one such tile
    /// to the next, so this is for ground that is filled and not outlined, where a cut
    /// does not show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub piecewise: Option<u8>,
    /// How a merging level turns the corners of the areas it dilates and erodes; mitred by
    /// default.
    #[serde(skip_serializing_if = "Corners::is_mitred")]
    pub corners: Corners,
}

impl Generalize {
    /// The zoom levels the chain builds, from `bottom` up to `top`.
    #[must_use]
    pub fn levels(&self) -> RangeInclusive<u8> {
        self.bottom..=self.top
    }

    /// The lowest level a value appears on.
    #[must_use]
    pub fn lowest_level(&self, value: &str) -> u8 {
        self.minzoom.get(value).copied().unwrap_or(self.bottom)
    }

    /// Whether level `zoom` of a line chain is drawn as a network.
    #[must_use]
    pub fn collapses(&self, zoom: u8) -> bool {
        self.collapse_up_to.is_some_and(|highest| zoom <= highest)
    }

    /// Whether a value enters level `zoom`: it is one of `values`, which admit every value
    /// when there are none, and the level is no lower than the value's `minzoom`.
    #[must_use]
    pub fn admits(&self, value: &str, zoom: u8) -> bool {
        (self.values.is_empty() || self.values.iter().any(|admitted| admitted == value))
            && self.lowest_level(value) <= zoom
    }
}

/// How a merging level turns a corner when it dilates an area and erodes it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    /// Kept as corners, for areas drawn by hand along fences and roads.
    #[default]
    Mitred,
    /// Cut off, for ground traced from a raster, whose corners are steps no one drew.
    Bevelled,
}

impl Corners {
    #[expect(clippy::trivially_copy_pass_by_ref, reason = "serde hands a reference")]
    fn is_mitred(&self) -> bool {
        *self == Corners::Mitred
    }
}

/// Which way the lines of a chain run, which decides how a level drawn as a network follows
/// them through the places where they meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Flow {
    /// Either way, as roads do: a line is followed into the one that turns least.
    #[default]
    Either,
    /// The way each line runs, as rivers do: a line is followed from its finish into the
    /// start of another, and where several flow into one, along the longest way upstream.
    Downstream,
}

impl Flow {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "serde's skip_serializing_if hands over a reference"
    )]
    fn is_either(&self) -> bool {
        *self == Flow::Either
    }
}

/// A size in pixels that may change from level to level.
///
/// Written as a number, the same at every level, or as stops, a level and a size and a level
/// and a size, `[4, 16, 8, 2]`, levels rising: the size at a level between two stops is
/// interpolated linearly, and held at the first stop's below it and the last's above it.
/// That is not what a theme's width stops do, which are zero below the first stop and double
/// with each zoom above the last: a width follows the ground, and a threshold on what a level
/// keeps does not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Pixels {
    Fixed(f64),
    Stops(Vec<f64>),
}

impl Pixels {
    /// The size at a level.
    #[must_use]
    pub fn at(&self, zoom: u8) -> f64 {
        let stops = match self {
            Pixels::Fixed(size) => return *size,
            Pixels::Stops(stops) => stops,
        };
        let zoom = f64::from(zoom);
        let pairs: Vec<(f64, f64)> = stops
            .as_chunks::<2>()
            .0
            .iter()
            .map(|[level, size]| (*level, *size))
            .collect();
        let Some(&(first, below)) = pairs.first() else {
            return 0.0;
        };
        if zoom <= first {
            return below;
        }
        for window in pairs.windows(2) {
            let ((low, from), (high, to)) = (window[0], window[1]);
            if zoom <= high {
                return from + (to - from) * (zoom - low) / (high - low);
            }
        }
        pairs[pairs.len() - 1].1
    }

    /// Why the size cannot be read, if it cannot.
    fn refusal(&self) -> Option<&'static str> {
        let size = |value: f64| value.is_finite() && value >= 0.0;
        match self {
            Pixels::Fixed(value) => {
                (!size(*value)).then_some("a size in pixels, so a number no less than zero")
            }
            Pixels::Stops(stops) => {
                let pairs = stops.chunks(2);
                let levels: Vec<f64> = stops.iter().step_by(2).copied().collect();
                let level = |value: f64| {
                    value.fract() == 0.0 && (0.0..=f64::from(u8::MAX)).contains(&value)
                };
                if stops.is_empty() || stops.len() % 2 != 0 {
                    Some("stops, so pairs of a level and a size")
                } else if pairs.clone().any(|pair| !level(pair[0]) || !size(pair[1])) {
                    Some("stops, so whole levels and sizes in pixels no less than zero")
                } else if levels.windows(2).any(|pair| pair[0] >= pair[1]) {
                    Some("stops, so levels that rise")
                } else {
                    None
                }
            }
        }
    }
}

/// The members an earlier version of this block spelled differently, and what they are
/// called now. `below` was one past the top level, so it is not a plain rename.
const RENAMED: [(&str, &str); 5] = [
    ("below", "top (one less: below 13 is top 12)"),
    ("mergeAbove", "merge_down_to"),
    ("area", "min_area"),
    ("areaBelowMerge", "min_area_unmerged"),
    ("length", "min_length"),
];

/// A generalize block as it is written, before its defaults are filled in and its members
/// are checked against the layer that declares it.
#[derive(Deserialize)]
pub(super) struct RawGeneralize {
    by: Option<String>,
    #[serde(default)]
    values: Vec<String>,
    #[serde(default)]
    kind: ChainKind,
    top: Option<u8>,
    bottom: Option<u8>,
    merge_down_to: Option<u8>,
    gap: Option<f64>,
    tolerance: Option<f64>,
    min_area: Option<f64>,
    min_area_unmerged: Option<f64>,
    #[serde(default)]
    keep: Vec<String>,
    #[serde(default)]
    minzoom: BTreeMap<String, u8>,
    min_length: Option<Pixels>,
    collapse_up_to: Option<u8>,
    #[serde(default)]
    flow: Flow,
    filter: Option<Expression>,
    piecewise: Option<u8>,
    #[serde(default)]
    corners: Corners,
    #[serde(flatten)]
    unknown: Map<String, Json>,
}

impl RawGeneralize {
    /// The block with its defaults filled in, or a refusal naming the layer.
    pub(super) fn resolve(self, layer: &str) -> Result<Generalize> {
        if let Some(member) = self.unknown.keys().next() {
            let hint = RENAMED
                .iter()
                .find(|(old, _)| old == member)
                .map_or_else(String::new, |(_, new)| {
                    format!("; it is now written as {new}")
                });
            return Err(Error::invalid(format!(
                "Layer '{layer}' declares 'generalize.{member}', which is not a parameter of \
                 a chain{hint}."
            )));
        }
        let Some(by) = self.by else {
            return Err(Error::invalid(format!(
                "Layer '{layer}' declares generalize without 'by', the attribute neighbours \
                 must share to be merged."
            )));
        };
        let generalize = Generalize {
            by,
            values: self.values,
            kind: self.kind,
            top: self.top.unwrap_or(12),
            bottom: self.bottom.unwrap_or(1),
            merge_down_to: self.merge_down_to.unwrap_or(4),
            gap: self.gap.unwrap_or(1.1),
            tolerance: self.tolerance.unwrap_or(1.0),
            min_area: self.min_area.unwrap_or(32.0),
            min_area_unmerged: self.min_area_unmerged.unwrap_or(16.0),
            keep: self.keep,
            minzoom: self.minzoom,
            min_length: self.min_length.unwrap_or(Pixels::Fixed(2.0)),
            collapse_up_to: self.collapse_up_to,
            flow: self.flow,
            filter: self.filter,
            piecewise: self.piecewise,
            corners: self.corners,
        };
        if generalize.piecewise.is_some() && generalize.kind == ChainKind::Lines {
            return Err(Error::invalid(format!(
                "Layer '{layer}' declares 'generalize.piecewise' for lines; lines are joined \
                 end to end across the whole collection, so only a chain of areas is built a \
                 tile at a time."
            )));
        }
        if generalize.bottom > generalize.top {
            return Err(Error::invalid(format!(
                "Layer '{layer}' generalizes from 'top' {} down to 'bottom' {}; a chain runs \
                 down, so the bottom is no higher than the top.",
                generalize.top, generalize.bottom
            )));
        }
        for (member, value) in [
            ("gap", generalize.gap),
            ("tolerance", generalize.tolerance),
            ("min_area", generalize.min_area),
            ("min_area_unmerged", generalize.min_area_unmerged),
        ] {
            if !(value.is_finite() && value >= 0.0) {
                return Err(Error::invalid(format!(
                    "Layer '{layer}' declares 'generalize.{member}' as {value}; it is a size \
                     in pixels, so a number no less than zero."
                )));
            }
        }
        if let Some(refusal) = generalize.min_length.refusal() {
            return Err(Error::invalid(format!(
                "Layer '{layer}' declares 'generalize.min_length' as {}; it is {refusal}.",
                serde_json::to_string(&generalize.min_length).unwrap_or_default()
            )));
        }
        Ok(generalize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(generalize: &str) -> Result<MapSpec> {
        MapSpec::parse(&format!(
            r#"{{"name":"test","layers":[{{"id":"a","type":"fill","sourceLayer":"landuse",
                "sourceQueries":[{{"minzoom":1,"from":"landuse"}},{{"minzoom":13,"from":"other"}}],
                "generalize":{generalize}}}]}}"#
        ))
    }

    #[test]
    fn only_areas_are_built_a_tile_at_a_time() {
        let areas = layer(r#"{"by":"landuse","piecewise":3}"#).unwrap();
        let generalize = areas.layers[0].generalize.as_ref().unwrap();
        assert_eq!(generalize.piecewise, Some(3));
        let lines = layer(r#"{"by":"landuse","kind":"lines","piecewise":3}"#);
        assert!(lines.unwrap_err().to_string().contains("piecewise"));
    }

    #[test]
    fn fills_in_the_defaults_of_section_nine() {
        let spec = layer(r#"{"by":"landuse"}"#).unwrap();
        let generalize = spec.layers[0].generalize.as_ref().unwrap();
        assert_eq!(generalize.kind, ChainKind::Areas);
        assert_eq!(generalize.levels(), 1..=12);
        assert_eq!(generalize.merge_down_to, 4);
        assert!((generalize.gap - 1.1).abs() < f64::EPSILON);
        assert!((generalize.min_area - 32.0).abs() < f64::EPSILON);
        assert!((generalize.min_area_unmerged - 16.0).abs() < f64::EPSILON);
        assert_eq!(generalize.min_length, Pixels::Fixed(2.0));
        assert!(generalize.values.is_empty() && generalize.keep.is_empty());
    }

    #[test]
    fn reads_a_line_chain() {
        let spec = layer(
            r#"{"kind":"lines","by":"highway","values":["motorway","residential"],
                "minzoom":{"residential":11},"top":10,"bottom":4,"filter":["!",["has","x"]]}"#,
        )
        .unwrap();
        let generalize = spec.layers[0].generalize.as_ref().unwrap();
        assert_eq!(generalize.kind, ChainKind::Lines);
        assert_eq!(generalize.lowest_level("residential"), 11);
        assert_eq!(generalize.lowest_level("motorway"), 4);
        assert!(generalize.filter.is_some());
        assert!(
            !generalize.collapses(4),
            "no level is a network unless one is named"
        );
    }

    #[test]
    fn a_length_may_change_from_level_to_level() {
        let spec = layer(r#"{"kind":"lines","by":"highway","min_length":[4,16,8,2]}"#).unwrap();
        let length = &spec.layers[0].generalize.as_ref().unwrap().min_length;
        let at = |zoom| length.at(zoom);
        assert!((at(3) - 16.0).abs() < 1e-9 && (at(4) - 16.0).abs() < 1e-9);
        assert!((at(6) - 9.0).abs() < 1e-9);
        assert!((at(8) - 2.0).abs() < 1e-9 && (at(12) - 2.0).abs() < 1e-9);
        assert!((Pixels::Fixed(3.0).at(9) - 3.0).abs() < 1e-9);
        // A number is written back as it was read, so a chain that does not use stops keeps
        // the version it had.
        assert_eq!(serde_json::to_string(&Pixels::Fixed(2.0)).unwrap(), "2.0");
    }

    #[test]
    fn refuses_stops_that_are_not_stops() {
        for stops in ["[4,16,8]", "[8,2,4,16]", "[4.5,2]", "[4,-1]", "[]"] {
            let error = layer(&format!(r#"{{"by":"landuse","min_length":{stops}}}"#))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("'generalize.min_length'"),
                "{stops}: {error}"
            );
        }
    }

    #[test]
    fn a_line_chain_is_a_network_up_to_the_level_it_names() {
        let spec = layer(r#"{"kind":"lines","by":"highway","collapse_up_to":8}"#).unwrap();
        let generalize = spec.layers[0].generalize.as_ref().unwrap();
        assert!(generalize.collapses(8) && generalize.collapses(1));
        assert!(!generalize.collapses(9));
        assert_eq!(generalize.flow, Flow::Either);
        // Either way is the default, and is not written out: a chain that does not say keeps
        // the version it had.
        let json = serde_json::to_string(generalize).unwrap();
        assert!(!json.contains("flow"), "{json}");
        let spec = layer(r#"{"kind":"lines","by":"waterway","flow":"downstream"}"#).unwrap();
        assert_eq!(
            spec.layers[0].generalize.as_ref().unwrap().flow,
            Flow::Downstream
        );
    }

    #[test]
    fn names_the_chain_after_the_first_query() {
        let spec = layer(r#"{"by":"landuse"}"#).unwrap();
        let chains = chains(&spec).unwrap();
        assert_eq!(chains.len(), 1);
        assert_eq!(chains[0].source, "landuse");
        assert_eq!(level(&chains[0].source, 9), "landuse.z9");
    }

    #[test]
    fn refuses_a_chain_that_does_not_run_down() {
        let error = layer(r#"{"by":"landuse","top":4,"bottom":6}"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("'top'"), "{error}");
    }

    #[test]
    fn refuses_a_negative_size() {
        let error = layer(r#"{"by":"landuse","gap":-1}"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("'generalize.gap'"), "{error}");
    }

    #[test]
    fn refuses_a_parameter_under_its_old_name() {
        let error = layer(r#"{"by":"landuse","mergeAbove":5}"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("merge_down_to"), "{error}");
        let error = layer(r#"{"by":"landuse","colour":5}"#)
            .unwrap_err()
            .to_string();
        assert!(error.contains("'generalize.colour'"), "{error}");
    }

    #[test]
    fn refuses_a_chain_without_by() {
        let error = layer(r#"{"values":["park"]}"#).unwrap_err().to_string();
        assert!(error.contains("'by'"), "{error}");
    }

    #[test]
    fn refuses_a_chain_on_a_layer_without_queries() {
        let error = MapSpec::parse(
            r#"{"name":"test","layers":[{"id":"a","type":"fill","sourceLayer":"landuse",
                "generalize":{"by":"landuse"}}]}"#,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("no query to generalize"), "{error}");
    }
}
