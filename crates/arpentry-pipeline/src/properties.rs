//! Features as an expression reads them.

use arpentry_collection::{Collection, Feature, FeatureRef, Key, ValueRef};
use arpentry_maplibre::expression::{Expression, Properties, Value};

/// The properties a filter reads, each found once among the keys of the collection the
/// filter is asked of: `None` for one no feature of the collection has.
///
/// A filter is asked of every feature of every tile, and it names its properties by their
/// spelling. Finding a spelling among a collection's thousands of keys for each feature
/// was a third of what drawing a tile cost; among the two or three a filter reads, it is
/// next to nothing.
pub(crate) struct Reads(Vec<(String, Option<Key>)>);

impl Reads {
    pub(crate) fn of(filter: &Expression, collection: &Collection) -> Self {
        fn names<'e>(expression: &'e Expression, found: &mut Vec<&'e str>) {
            if let Expression::Get(name) | Expression::Has(name) = expression {
                found.push(name);
            }
            for argument in expression.arguments() {
                names(argument, found);
            }
        }
        let mut found = Vec::new();
        names(filter, &mut found);
        found.sort_unstable();
        found.dedup();
        Self(
            found
                .into_iter()
                .map(|name| (name.to_owned(), collection.key(name)))
                .collect(),
        )
    }
}

/// A stored feature, as a filter reads it: by the keys the filter was found to read, and
/// by spelling for any other.
pub(crate) struct Stored<'f, 'a> {
    pub(crate) feature: &'f FeatureRef<'a>,
    pub(crate) reads: &'f Reads,
}

impl Properties for Stored<'_, '_> {
    fn property(&self, key: &str) -> Option<Value> {
        let stored = match self.reads.0.iter().find(|(name, _)| name == key) {
            Some((_, found)) => self.feature.value((*found)?),
            None => self.feature.get(key),
        };
        stored.map(value)
    }

    fn geometry_type(&self) -> Option<&'static str> {
        Some(self.feature.geometry_type())
    }
}

/// A feature a recipe holds, as a filter reads it.
pub(crate) struct Owned<'f>(pub(crate) &'f Feature);

impl Properties for Owned<'_> {
    fn property(&self, key: &str) -> Option<Value> {
        self.0.get(key).map(|stored| value(stored.as_ref()))
    }

    fn geometry_type(&self) -> Option<&'static str> {
        Some(match &self.0.geometry {
            geo::Geometry::Point(_) => "Point",
            geo::Geometry::MultiPoint(_) => "MultiPoint",
            geo::Geometry::Line(_) | geo::Geometry::LineString(_) => "LineString",
            geo::Geometry::MultiLineString(_) => "MultiLineString",
            geo::Geometry::MultiPolygon(_) => "MultiPolygon",
            _ => "Polygon",
        })
    }
}

fn value(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::String(string) => Value::String(string.to_owned()),
        ValueRef::Bool(boolean) => Value::Bool(boolean),
        number => Value::Number(number.as_f64().unwrap_or(f64::NAN)),
    }
}

/// Whether a feature passes a filter.
///
/// A filter that cannot be evaluated against a feature -- a comparison of a string with a
/// number, say -- does not pass it, which is what the style specification says a renderer
/// does. What could never be evaluated against any feature is refused when the map is
/// opened, by [`check`].
pub(crate) fn passes(filter: &Expression, feature: &dyn Properties) -> bool {
    filter.matches(feature).unwrap_or(false)
}

/// Why a filter can never be evaluated against a feature, or `None` when it can.
///
/// A filter is evaluated per feature, so what it reads has to be on the feature: the zoom is
/// the viewport's, `within` needs a second geometry, and an operator this crate does not
/// model cannot be evaluated at all.
pub(crate) fn check(filter: &Expression) -> Option<String> {
    match filter {
        Expression::Zoom | Expression::Interpolate(..) | Expression::Step(..) => Some(format!(
            "'{}' reads the zoom, which a filter over features cannot; give the query a zoom \
             range instead",
            filter.name()
        )),
        Expression::Within(_) | Expression::Unknown(..) => Some(format!(
            "'{}' cannot be evaluated against a feature",
            filter.name()
        )),
        other => other.arguments().into_iter().find_map(check),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_what_cannot_be_evaluated_per_feature() {
        let parse = |json: &str| Expression::parse(json).unwrap();
        assert!(check(&parse(r#"["==", ["get", "highway"], "motorway"]"#)).is_none());
        assert!(check(&parse(r#"["all", ["has", "a"], [">", ["zoom"], 3]]"#)).is_some());
        assert!(check(&parse(r#"["frobnicate", 1]"#)).is_some());
    }
}
