//! What a style requires of the tiles it is drawn from, at one zoom level.
//!
//! A style names the attributes it reads and the zoom levels at which it draws. A tileset
//! that ships more than that pays for it in every tile, and one that ships less loses
//! features. Deriving the first from the second keeps the two in step, which hand
//! maintenance does not: the basemap this was written for shipped 922 distinct attributes
//! on a layer whose style reads 40.
//!
//! Two rules make the answer safe to act on. The analysis widens rather than narrows: an
//! expression that is not understood contributes its attributes as unbounded rather than
//! contributing nothing, so an unmodelled construct costs bytes and never costs features.
//! And zoom is a half open interval, not a point: a tile at zoom z is drawn for map zooms
//! z up to z+1, so a layer is required at z when it draws anywhere in that span. The
//! basemap fades buildings in from an opacity of zero at 13 to one at 13.5, so buildings
//! are invisible at exactly 13 and essential immediately after, and both are served by the
//! z13 tile.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::RangeInclusive;

use crate::Result;
use crate::expression::{Expression, Value};
use crate::style::{Style, StyleLayer};

/// Paint and layout properties that hide a layer when they reach zero. A layer whose
/// size, width or opacity is zero across a whole zoom span draws nothing there, whatever
/// its filter says.
const VANISHING: [&str; 9] = [
    "fill-opacity",
    "line-opacity",
    "line-width",
    "text-opacity",
    "text-size",
    "icon-opacity",
    "icon-size",
    "fill-extrusion-opacity",
    "fill-extrusion-height",
];

const MAX_ZOOM: f64 = 24.0;

/// The attributes one source layer must carry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attributes {
    keys: BTreeSet<String>,
    carried: BTreeSet<String>,
    values: BTreeMap<String, BTreeSet<String>>,
}

impl Attributes {
    /// Every attribute the tiles must carry.
    #[must_use]
    pub fn keys(&self) -> &BTreeSet<String> {
        &self.keys
    }

    /// The attributes among them that nothing is drawn with, asked for by a layer that
    /// wants them in the tile for whoever reads it rather than for the map.
    #[must_use]
    pub fn carried(&self) -> &BTreeSet<String> {
        &self.carried
    }

    /// The values compared against, for the attributes compared only against literals.
    /// An attribute absent from this map is read in a way that admits any value.
    #[must_use]
    pub fn values(&self) -> &BTreeMap<String, BTreeSet<String>> {
        &self.values
    }

    /// Whether the style only ever compares an attribute against literals.
    #[must_use]
    pub fn is_bounded(&self, key: &str) -> bool {
        self.values.contains_key(key)
    }

    /// The attributes the style draws with: what it reads less what it only asks to be
    /// carried. A feature has to carry one of these to be drawn as anything at all;
    /// carrying an identifier and nothing else still draws nothing.
    #[must_use]
    pub fn drawn(&self) -> BTreeSet<String> {
        self.keys.difference(&self.carried).cloned().collect()
    }
}

/// What each source layer must carry for tiles at a zoom, keyed by source layer, with the
/// attributes some layers ask to be carried without drawing with them, keyed by layer id.
/// A source layer no style layer draws at this zoom is absent.
///
/// An attribute is carried where the layer that asks for it draws, and nowhere else, so
/// asking for one costs bytes only where a reader can reach the feature it belongs to.
///
/// # Errors
///
/// [`Error::Invalid`](crate::Error::Invalid) if a filter or a property of the style is
/// not an expression.
pub fn demand(
    style: &Style,
    zoom: u8,
    carried: &BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Attributes>> {
    Ok(Demands::prepare(style, carried)?.at(zoom))
}

/// Whether a style layer draws anything on a tile at the given zoom, which is to say
/// anywhere in the span that tile serves.
///
/// # Errors
///
/// [`Error::Invalid`](crate::Error::Invalid) if a property of the layer is not an
/// expression.
pub fn draws(layer: &StyleLayer, zoom: u8) -> Result<bool> {
    Ok(Prepared::of(layer, &[])?.draws(zoom..=zoom))
}

/// A style read once, so that its demand can be asked at every zoom without parsing
/// its expressions again: reading one walks thousands of properties, and parsing them
/// dominates the cost.
pub(super) struct Demands {
    layers: Vec<Prepared>,
}

impl Demands {
    pub(super) fn prepare(style: &Style, carried: &BTreeMap<String, Vec<String>>) -> Result<Self> {
        let layers = style
            .layers
            .iter()
            .filter(|layer| layer.source_layer.is_some())
            .map(|layer| Prepared::of(layer, carried.get(&layer.id).map_or(&[], Vec::as_slice)))
            .collect::<Result<_>>()?;
        Ok(Demands { layers })
    }

    pub(super) fn at(&self, zoom: u8) -> BTreeMap<String, Attributes> {
        self.over(zoom..=zoom)
    }

    /// The demand of a tile read for every zoom in `zooms`, not only its own: the deepest
    /// tile of an archive, from which a reader cuts the zooms nobody stored.
    pub(super) fn over(&self, zooms: RangeInclusive<u8>) -> BTreeMap<String, Attributes> {
        let mut builders: BTreeMap<&str, Builder> = BTreeMap::new();
        for layer in &self.layers {
            if !layer.draws(zooms.clone()) {
                continue;
            }
            let builder = builders.entry(&layer.source_layer).or_default();
            for key in &layer.carried {
                builder.carried(key);
            }
            for expression in &layer.reads {
                collect(expression, builder);
            }
        }
        builders
            .into_iter()
            .map(|(source, builder)| (source.to_owned(), builder.build()))
            .collect()
    }
}

/// A style layer with its expressions parsed.
struct Prepared {
    source_layer: String,
    minzoom: f64,
    maxzoom: f64,
    /// The properties that hide the layer when they reach zero, as far as it sets them.
    vanishing: Vec<Expression>,
    /// The filter and every property, which is what the layer reads attributes through.
    reads: Vec<Expression>,
    carried: Vec<String>,
}

impl Prepared {
    fn of(layer: &StyleLayer, carried: &[String]) -> Result<Self> {
        let mut reads = Vec::new();
        if let Some(filter) = &layer.filter {
            reads.push(Expression::from_json(filter)?);
        }
        for properties in [&layer.layout, &layer.paint].into_iter().flatten() {
            for value in properties.values() {
                reads.push(Expression::from_json(value)?);
            }
        }
        let vanishing = VANISHING
            .iter()
            .filter_map(|property| layer.property(property))
            .map(Expression::from_json)
            .collect::<Result<_>>()?;
        // `visibility` is not read: a layer a style hides is there for a reader to show, which
        // a page does without asking for the tiles again, so they carry what it draws with.
        Ok(Prepared {
            source_layer: layer.source_layer.clone().unwrap_or_default(),
            minzoom: layer
                .minzoom
                .as_ref()
                .and_then(serde_json::Number::as_f64)
                .unwrap_or(0.0),
            maxzoom: layer
                .maxzoom
                .as_ref()
                .and_then(serde_json::Number::as_f64)
                .unwrap_or(MAX_ZOOM),
            vanishing,
            reads,
            carried: carried.to_vec(),
        })
    }

    /// Whether the layer draws anywhere on tiles read for `zooms`.
    fn draws(&self, zooms: RangeInclusive<u8>) -> bool {
        // The span of map zooms these tiles are drawn for, narrowed to where the layer is
        // enabled.
        let (from, to) = (f64::from(*zooms.start()), f64::from(*zooms.end()) + 1.0);
        if to <= self.minzoom || from >= self.maxzoom {
            return false;
        }
        let (from, to) = (from.max(self.minzoom), to.min(self.maxzoom));
        // A property that cannot be bounded is assumed to draw.
        !self
            .vanishing
            .iter()
            .any(|property| bounds(property, from, to).is_some_and(|(_, max)| max == 0.0))
    }
}

// --- attributes --------------------------------------------------------------------

fn collect(expression: &Expression, builder: &mut Builder) {
    // An equality against a literal is the one shape that bounds the values an attribute
    // may take, and the only one a generated query can turn into an IN clause. Every
    // other shape, an inequality or a match with a fallback among them, leaves the
    // attribute unbounded.
    if let Expression::Equal(left, right) = expression
        && (bind(left, right, builder) || bind(right, left, builder))
    {
        return;
    }
    match expression {
        Expression::Get(key) | Expression::Has(key) => builder.unbounded(key),
        other => {
            for child in other.arguments() {
                collect(child, builder);
            }
        }
    }
}

fn bind(attribute: &Expression, value: &Expression, builder: &mut Builder) -> bool {
    match (attribute, value) {
        (Expression::Get(key), Expression::Literal(literal)) if *literal != Value::Null => {
            builder.bounded(key, literal.to_text());
            true
        }
        _ => false,
    }
}

// --- zoom --------------------------------------------------------------------------

/// The range a zoom driven expression spans over the half open interval, or `None` when it
/// cannot be determined, which the caller reads as "assume it draws".
fn bounds(expression: &Expression, from: f64, to: f64) -> Option<(f64, f64)> {
    match expression {
        Expression::Literal(Value::Number(number)) => Some((*number, *number)),
        Expression::Interpolate(_, input, stops) if **input == Expression::Zoom => {
            let points = points(stops)?;
            if points.is_empty() {
                return None;
            }
            // Interpolation is piecewise monotonic between stops, so the extremes over
            // an interval are reached at its ends or at a stop inside it.
            extremes(probes(&points, from, to).map(|probe| interpolate(&points, probe)))
        }
        Expression::Step(input, fallback, stops) if **input == Expression::Zoom => {
            let Expression::Literal(Value::Number(first)) = **fallback else {
                return None;
            };
            let points = points(stops)?;
            extremes(probes(&points, from, to).map(|probe| {
                points
                    .iter()
                    .rev()
                    .find(|(stop, _)| probe >= *stop)
                    .map_or(first, |(_, value)| *value)
            }))
        }
        _ => None,
    }
}

fn extremes(values: impl Iterator<Item = f64>) -> Option<(f64, f64)> {
    values.fold(None, |extremes, value| match extremes {
        None => Some((value, value)),
        Some((min, max)) => Some((min.min(value), max.max(value))),
    })
}

/// The zoom levels at which an interval has to be sampled: its ends and any stop within
/// it. The interval is half open, so its upper end is approached but never reached.
fn probes(points: &[(f64, f64)], from: f64, to: f64) -> impl Iterator<Item = f64> + '_ {
    std::iter::once(from)
        .chain(
            points
                .iter()
                .map(|(stop, _)| *stop)
                .filter(move |stop| *stop > from && *stop < to),
        )
        .chain(std::iter::once(next_down(to)))
}

/// The largest number below a positive one.
fn next_down(value: f64) -> f64 {
    f64::from_bits(value.to_bits() - 1)
}

/// Reads alternating input and output literals, sorted by input, or `None` if any of them
/// is not a number.
fn points(stops: &[Expression]) -> Option<Vec<(f64, f64)>> {
    if !stops.len().is_multiple_of(2) {
        return None;
    }
    let mut points = stops
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| match (&pair[0], &pair[1]) {
            (
                Expression::Literal(Value::Number(input)),
                Expression::Literal(Value::Number(output)),
            ) => Some((*input, *output)),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    points.sort_by(|left, right| left.0.total_cmp(&right.0));
    Some(points)
}

/// Two stops at the same zoom are the same number to the bit, not a rounding case.
#[allow(clippy::float_cmp)]
fn interpolate(points: &[(f64, f64)], zoom: f64) -> f64 {
    let (first, last) = (points[0], points[points.len() - 1]);
    if zoom <= first.0 {
        return first.1;
    }
    if zoom >= last.0 {
        return last.1;
    }
    for pair in points.windows(2) {
        let (low, high) = (pair[0], pair[1]);
        if zoom >= low.0 && zoom <= high.0 {
            if high.0 == low.0 {
                return high.1;
            }
            // Linear between the stops. An exponential base makes the curve sag between
            // them but keeps the same endpoints, so the extremes of the interval are
            // unchanged.
            return low.1 + (high.1 - low.1) * (zoom - low.0) / (high.0 - low.0);
        }
    }
    last.1
}

// --- plumbing ----------------------------------------------------------------------

#[derive(Default)]
struct Builder {
    keys: BTreeSet<String>,
    values: BTreeMap<String, BTreeSet<String>>,
    unbounded: HashSet<String>,
    drawn: HashSet<String>,
    carried: BTreeSet<String>,
}

impl Builder {
    fn bounded(&mut self, key: &str, value: String) {
        self.keys.insert(key.to_owned());
        self.drawn.insert(key.to_owned());
        if !self.unbounded.contains(key) {
            self.values.entry(key.to_owned()).or_default().insert(value);
        }
    }

    fn unbounded(&mut self, key: &str) {
        self.keys.insert(key.to_owned());
        self.drawn.insert(key.to_owned());
        self.unbounded.insert(key.to_owned());
        self.values.remove(key);
    }

    /// Carrying an attribute says nothing about the values it takes, and asks nothing of
    /// them: an attribute that is also drawn with keeps the values its filters bound it
    /// to, and one that is only carried is absent from the map, which reads as admitting
    /// any value.
    fn carried(&mut self, key: &str) {
        self.keys.insert(key.to_owned());
        self.carried.insert(key.to_owned());
    }

    fn build(self) -> Attributes {
        // An attribute a second layer draws with is drawn with, whichever order the two
        // were seen in, so what is left carried is worked out at the end.
        let carried = self
            .carried
            .into_iter()
            .filter(|key| !self.drawn.contains(key))
            .collect();
        Attributes {
            keys: self.keys,
            carried,
            values: self.values,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(layers: &str) -> Style {
        serde_json::from_str(&format!("{{\"version\":8,\"layers\":[{layers}]}}")).unwrap()
    }

    fn layer(body: &str) -> String {
        format!("{{\"id\":\"l\",\"type\":\"fill\",\"source-layer\":\"s\",{body}}}")
    }

    fn keys(style: &Style, zoom: u8) -> Vec<String> {
        demand(style, zoom, &BTreeMap::new()).unwrap()["s"]
            .keys()
            .iter()
            .cloned()
            .collect()
    }

    fn has(style: &Style, zoom: u8) -> bool {
        demand(style, zoom, &BTreeMap::new())
            .unwrap()
            .contains_key("s")
    }

    fn carrying(layer: &str, attributes: &[&str]) -> BTreeMap<String, Vec<String>> {
        BTreeMap::from([(
            layer.to_owned(),
            attributes.iter().map(|a| (*a).to_owned()).collect(),
        )])
    }

    #[test]
    fn reads_the_attributes_a_filter_names() {
        let style = read(&layer("\"filter\":[\"==\",[\"get\",\"building\"],\"yes\"]"));
        assert_eq!(keys(&style, 14), ["building"]);
    }

    #[test]
    fn reads_the_attributes_a_layout_names() {
        let style = read(&layer("\"layout\":{\"text-field\":[\"get\",\"name\"]}"));
        assert_eq!(keys(&style, 14), ["name"]);
    }

    /// Buildings fade in from an opacity of zero at 13 to one at 13.5, so they are
    /// invisible at exactly 13 and needed just after it, and both come from the z13 tile.
    #[test]
    fn requires_a_layer_that_only_appears_inside_the_zoom_span() {
        let style = read(&layer(
            "\"filter\":[\"==\",[\"get\",\"building\"],\"yes\"],\
             \"paint\":{\"fill-opacity\":[\"interpolate\",[\"linear\"],[\"zoom\"],13,0,13.5,1]}",
        ));
        assert!(has(&style, 13), "needed for map zooms 13.5 to 14");
        assert!(!has(&style, 12), "invisible across the whole of z12");
    }

    #[test]
    fn drops_a_layer_that_vanishes_across_the_whole_span() {
        let style = read(
            "{\"id\":\"l\",\"type\":\"line\",\"source-layer\":\"s\",\"paint\":{\"line-opacity\":0}}",
        );
        assert!(!has(&style, 14));
    }

    /// A layer hidden in the style is shown on request, with no new tiles to draw it from.
    #[test]
    fn requires_a_layer_the_style_hides() {
        let style = read(&layer(
            "\"layout\":{\"visibility\":\"none\"},\"filter\":[\"has\",\"height\"]",
        ));
        assert_eq!(keys(&style, 14), ["height"]);
    }

    #[test]
    fn drops_a_layer_outside_its_zoom_range() {
        let style = read(&layer("\"minzoom\":14,\"filter\":[\"has\",\"shop\"]"));
        assert!(!has(&style, 12));
        assert!(has(&style, 14));
    }

    #[test]
    fn reads_through_an_expression_it_does_not_model() {
        let style = read(&layer(
            "\"filter\":[\"in\",[\"get\",\"amenity\"],[\"literal\",[\"bar\",\"cafe\"]]]",
        ));
        assert_eq!(keys(&style, 14), ["amenity"]);
        let style = read(&layer(
            "\"paint\":{\"fill-color\":[\"to-color\",[\"get\",\"colour\"]]}",
        ));
        assert_eq!(keys(&style, 14), ["colour"]);
    }

    #[test]
    fn assumes_a_layer_draws_when_its_opacity_cannot_be_bounded() {
        let style = read(&layer(
            "\"filter\":[\"has\",\"shop\"],\"paint\":{\"fill-opacity\":[\"case\",[\"has\",\"x\"],0,0]}",
        ));
        assert!(has(&style, 14));
    }

    #[test]
    fn steps_are_bounded_over_the_span() {
        let style = read(&layer(
            "\"paint\":{\"fill-opacity\":[\"step\",[\"zoom\"],0,15,1]}",
        ));
        assert!(
            !has(&style, 14),
            "zero up to the step at 15, which the z14 tile never reaches"
        );
        assert!(has(&style, 15));
    }

    #[test]
    fn reads_the_attribute_of_a_negated_has() {
        let style = read(&layer("\"filter\":[\"!has\",\"name\"]"));
        assert_eq!(keys(&style, 14), ["name"]);
    }

    #[test]
    fn accepts_a_layer_without_a_filter() {
        let style = read(&layer("\"filter\":[]"));
        assert!(keys(&style, 14).is_empty());
    }

    #[test]
    fn bounds_the_values_compared_with_equality() {
        let style = read(&layer(
            "\"filter\":[\"any\",[\"==\",[\"get\",\"power\"],\"plant\"],[\"==\",[\"get\",\"power\"],\"substation\"]]",
        ));
        let attributes = &demand(&style, 14, &BTreeMap::new()).unwrap()["s"];
        assert!(attributes.is_bounded("power"));
        assert_eq!(
            attributes.values()["power"],
            BTreeSet::from(["plant".to_owned(), "substation".to_owned()])
        );
    }

    #[test]
    fn leaves_the_values_unbounded_when_one_read_is_open() {
        let style = read(&layer(
            "\"filter\":[\"any\",[\"==\",[\"get\",\"building\"],\"yes\"],[\"!=\",[\"get\",\"building\"],\"no\"]]",
        ));
        let attributes = &demand(&style, 14, &BTreeMap::new()).unwrap()["s"];
        assert!(attributes.keys().contains("building"));
        assert!(
            !attributes.is_bounded("building"),
            "an inequality admits any value"
        );
    }

    #[test]
    fn merges_the_demand_of_every_layer_on_a_source() {
        let style = read(
            "{\"id\":\"a\",\"type\":\"fill\",\"source-layer\":\"s\",\"filter\":[\"has\",\"building\"]},\
             {\"id\":\"b\",\"type\":\"symbol\",\"source-layer\":\"s\",\"minzoom\":15,\
              \"layout\":{\"text-field\":[\"get\",\"addr:housenumber\"]}}",
        );
        assert_eq!(keys(&style, 14), ["building"]);
        assert_eq!(keys(&style, 15), ["addr:housenumber", "building"]);
    }

    #[test]
    fn carries_the_attributes_a_layer_asks_for() {
        let style = read(&layer("\"filter\":[\"has\",\"building\"]"));
        let attributes = &demand(&style, 14, &carrying("l", &["osm_id"])).unwrap()["s"];
        assert_eq!(
            attributes.keys(),
            &BTreeSet::from(["building".to_owned(), "osm_id".to_owned()])
        );
        assert_eq!(attributes.carried(), &BTreeSet::from(["osm_id".to_owned()]));
        assert_eq!(attributes.drawn(), BTreeSet::from(["building".to_owned()]));
    }

    #[test]
    fn carries_an_attribute_only_where_the_layer_asking_for_it_draws() {
        let style = read(&layer("\"minzoom\":15,\"filter\":[\"has\",\"building\"]"));
        let carried = carrying("l", &["osm_id"]);
        assert!(!demand(&style, 14, &carried).unwrap().contains_key("s"));
        assert_eq!(
            demand(&style, 15, &carried).unwrap()["s"].carried(),
            &BTreeSet::from(["osm_id".to_owned()])
        );
    }

    /// Carried is not the opposite of read but of drawn with: an attribute a second layer
    /// draws with is drawn with, and stays something a feature can be admitted by.
    #[test]
    fn does_not_call_an_attribute_carried_when_another_layer_draws_with_it() {
        let style = read(
            "{\"id\":\"a\",\"type\":\"fill\",\"source-layer\":\"s\"},\
             {\"id\":\"b\",\"type\":\"symbol\",\"source-layer\":\"s\",\"layout\":{\"text-field\":[\"get\",\"name\"]}}",
        );
        let attributes = &demand(&style, 14, &carrying("a", &["name"])).unwrap()["s"];
        assert!(attributes.carried().is_empty());
        assert_eq!(attributes.drawn(), BTreeSet::from(["name".to_owned()]));
    }

    #[test]
    fn leaves_the_values_of_a_drawn_attribute_bound_when_it_is_also_carried() {
        let style = read(&layer("\"filter\":[\"==\",[\"get\",\"power\"],\"plant\"]"));
        let attributes = &demand(&style, 14, &carrying("l", &["power"])).unwrap()["s"];
        assert!(attributes.is_bounded("power"));
        assert_eq!(
            attributes.values()["power"],
            BTreeSet::from(["plant".to_owned()])
        );
    }
}
