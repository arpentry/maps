//! What a collection holds: features, their tags and the zooms they are drawn at.

use geo::Geometry;

/// The zooms a feature may be drawn at: the half-open range `[min, end)`.
///
/// The same convention is used everywhere a range of zooms appears -- a feature, a query, a
/// layer -- so that two ranges meet when `a.min < b.end && b.min < a.end`, and the range
/// for one zoom `z` is `[z, z + 1)`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Zooms {
    min: u8,
    end: u8,
}

impl Zooms {
    /// Every zoom: what a feature is drawn at unless something says otherwise.
    pub const ALL: Zooms = Zooms {
        min: 0,
        end: u8::MAX,
    };

    /// The zooms from `min` up to, and not including, `end`; `None` when `min > end`. An
    /// empty range, `min == end`, is a range: it meets nothing.
    #[must_use]
    pub fn new(min: u8, end: u8) -> Option<Self> {
        (min <= end).then_some(Self { min, end })
    }

    /// The range holding one zoom.
    #[must_use]
    pub fn at(zoom: u8) -> Self {
        Self {
            min: zoom,
            end: zoom.saturating_add(1),
        }
    }

    /// The first zoom.
    #[must_use]
    pub fn min(self) -> u8 {
        self.min
    }

    /// The first zoom past the range.
    #[must_use]
    pub fn end(self) -> u8 {
        self.end
    }

    /// Whether the range holds a zoom.
    #[must_use]
    pub fn contains(self, zoom: u8) -> bool {
        self.min <= zoom && zoom < self.end
    }

    /// Whether the two ranges share a zoom. An empty range shares none.
    #[must_use]
    pub fn meets(self, other: Zooms) -> bool {
        self.min.max(other.min) < self.end.min(other.end)
    }

    /// The smallest range holding both.
    #[must_use]
    pub fn union(self, other: Zooms) -> Zooms {
        Zooms {
            min: self.min.min(other.min),
            end: self.end.max(other.end),
        }
    }
}

impl Default for Zooms {
    fn default() -> Self {
        Zooms::ALL
    }
}

/// A tag value: one of the scalar types a vector tile can carry.
#[derive(Clone, PartialEq, Debug)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Bool(bool),
}

impl Value {
    /// The value as a borrowed one.
    #[must_use]
    pub fn as_ref(&self) -> ValueRef<'_> {
        match self {
            Value::String(string) => ValueRef::String(string),
            Value::Integer(integer) => ValueRef::Integer(*integer),
            Value::Float(float) => ValueRef::Float(*float),
            Value::Bool(boolean) => ValueRef::Bool(*boolean),
        }
    }

    /// The value as a string, or `None` when it is not one.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        self.as_ref().as_str()
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::String(value.to_owned())
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::String(value)
    }
}

impl From<i64> for Value {
    fn from(value: i64) -> Self {
        Value::Integer(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::Float(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<ValueRef<'_>> for Value {
    fn from(value: ValueRef<'_>) -> Self {
        value.to_owned()
    }
}

/// A tag value borrowed from where it is stored.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ValueRef<'a> {
    String(&'a str),
    Integer(i64),
    Float(f64),
    Bool(bool),
}

impl<'a> ValueRef<'a> {
    /// The value as a string, borrowed from where the value is, or `None` when it is not
    /// one.
    #[must_use]
    pub fn as_str(&self) -> Option<&'a str> {
        match self {
            ValueRef::String(string) => Some(string),
            _ => None,
        }
    }

    /// The value as a number, or `None` when it is not one. Integers beyond 2^53 lose
    /// their last digits, as they do in any expression that compares them.
    #[must_use]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a number in an expression is an f64, as it is in the style specification"
    )]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            ValueRef::Integer(integer) => Some(*integer as f64),
            ValueRef::Float(float) => Some(*float),
            _ => None,
        }
    }

    /// The value as an owned one.
    #[must_use]
    pub fn to_owned(&self) -> Value {
        match self {
            ValueRef::String(string) => Value::String((*string).to_owned()),
            ValueRef::Integer(integer) => Value::Integer(*integer),
            ValueRef::Float(float) => Value::Float(*float),
            ValueRef::Bool(boolean) => Value::Bool(*boolean),
        }
    }
}

/// The tags of a feature: keys to values, each key at most once, kept in the order they
/// were first given.
///
/// A sequence rather than a map, because a feature carries a handful: walking five pairs
/// costs less than hashing a key, and the order is kept so that a feature written out
/// reads as it was built.
#[derive(Clone, Debug, Default)]
pub struct Tags(Vec<(String, Value)>);

/// Compares tags as a mapping rather than as a sequence: the same pairs in another order
/// are the same tags, which is what reading them back from JSON gives.
impl PartialEq for Tags {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter()
                .all(|(key, value)| other.get(key) == Some(value))
    }
}

impl Tags {
    /// No tags.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The value of a key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value)
    }

    /// Whether a key is present.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Sets a key, replacing its value where it is already present.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        let key = key.into();
        let value = value.into();
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some(pair) => pair.1 = value,
            None => self.0.push((key, value)),
        }
    }

    /// Removes a key, returning its value.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let index = self.0.iter().position(|(k, _)| k == key)?;
        Some(self.0.remove(index).1)
    }

    /// Keeps only the keys a predicate accepts.
    pub fn retain(&mut self, mut keep: impl FnMut(&str, &Value) -> bool) {
        self.0.retain(|(key, value)| keep(key, value));
    }

    /// The pairs, in the order they were first given.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &Value)> {
        self.0.iter().map(|(key, value)| (key.as_str(), value))
    }

    /// The number of keys.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Collects pairs, a later pair replacing an earlier one with the same key.
impl<K: Into<String>, V: Into<Value>> FromIterator<(K, V)> for Tags {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(pairs: I) -> Self {
        let mut tags = Tags::new();
        for (key, value) in pairs {
            tags.insert(key, value);
        }
        tags
    }
}

/// One geographic object.
///
/// A feature has no identifier: whoever stores it in a collection gives it one, so that
/// what a recipe returns cannot carry two of the same. The geometry is a point, a line, a
/// polygon or one of their multi forms, in Web Mercator metres.
#[derive(Clone, PartialEq, Debug)]
pub struct Feature {
    /// Where it may be drawn; every zoom unless something narrows it.
    pub zooms: Zooms,
    pub tags: Tags,
    pub geometry: Geometry<f64>,
}

impl Feature {
    /// A feature with no tags, drawn at every zoom.
    #[must_use]
    pub fn new(geometry: Geometry<f64>) -> Self {
        Self {
            zooms: Zooms::ALL,
            tags: Tags::new(),
            geometry,
        }
    }

    /// The feature with a tag set, or removed when the value is `None`.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl Into<Option<Value>>) -> Self {
        match value.into() {
            Some(value) => self.tags.insert(key, value),
            None => {
                self.tags.remove(key);
            }
        }
        self
    }

    /// The feature with another geometry.
    #[must_use]
    pub fn with_geometry(mut self, geometry: impl Into<Geometry<f64>>) -> Self {
        self.geometry = geometry.into();
        self
    }

    /// The feature drawn at other zooms.
    #[must_use]
    pub fn with_zooms(mut self, zooms: Zooms) -> Self {
        self.zooms = zooms;
        self
    }

    /// The value of a tag.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.tags.get(key)
    }

    /// Whether a tag is present.
    #[must_use]
    pub fn has(&self, key: &str) -> bool {
        self.tags.has(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_ranges_are_half_open() {
        let range = Zooms::new(9, 10).unwrap();
        assert!(range.contains(9) && !range.contains(10));
        assert!(range.meets(Zooms::at(9)));
        assert!(!range.meets(Zooms::at(10)));
        assert!(
            !Zooms::new(5, 5).unwrap().meets(Zooms::ALL),
            "empty meets nothing"
        );
        assert_eq!(Zooms::new(10, 9), None);
        assert_eq!(Zooms::at(u8::MAX).end(), u8::MAX);
    }

    #[test]
    fn a_key_is_held_once() {
        let mut tags: Tags = [
            ("a", Value::from(1)),
            ("b", Value::from(2)),
            ("a", Value::from(3)),
        ]
        .into_iter()
        .collect();
        assert_eq!(tags.len(), 2);
        assert_eq!(tags.get("a"), Some(&Value::Integer(3)));
        tags.insert("b", "x");
        assert_eq!(tags.iter().map(|(k, _)| k).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(tags.remove("a"), Some(Value::Integer(3)));
        assert!(!tags.has("a"));
    }

    #[test]
    fn with_none_removes() {
        let feature = Feature::new(geo::point!(x: 0.0, y: 0.0).into())
            .with("a", Value::from("x"))
            .with("a", None);
        assert!(feature.tags.is_empty());
    }
}
