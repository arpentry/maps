//! The expression language of the style specification.
//!
//! A style says what to draw, and how, in expressions: a filter is one, and so is every
//! property that depends on a feature or on the zoom. They are written as JSON arrays whose
//! first element names the operator, and this module reads them into an [`Expression`],
//! which can then be evaluated against a feature, walked by an analysis, or written back.
//!
//! The specification is larger than what is modelled here and keeps growing, and a style is
//! read for more than evaluation: an analysis that walks the tree to find out which
//! attributes a layer reads has to descend through an operator it does not recognise.
//! Failing to parse would stop it, and, worse, treating the node as empty would let it
//! conclude that a layer reads nothing. So an operator outside the model is kept as
//! [`Expression::Unknown`] with its arguments, which lets a traversal widen its answer
//! instead of narrowing it, and only evaluating it is refused.
//!
//! ```
//! use arpentry_maplibre::expression::{Expression, Value};
//! use arpentry_maplibre::vectortile::{self, Feature};
//! use geo::point;
//!
//! # fn main() -> arpentry_maplibre::Result<()> {
//! let filter = Expression::parse(r#"["==", ["get", "amenity"], "cafe"]"#)?;
//! let feature = Feature {
//!     id: None,
//!     tags: vec![("amenity".into(), vectortile::Value::from("cafe"))],
//!     geometry: point!(x: 1.0, y: 2.0).into(),
//! };
//! assert_eq!(filter.evaluate(&feature)?, Value::Bool(true));
//! # Ok(()) }
//! ```
//!
//! Ported from `Expressions.java` of
//! [Baremaps](https://github.com/baremaps/baremaps) (Apache-2.0), and changed since.

// Lengths and indices are far below the 2^53 at which an `f64` stops counting exactly.
#![allow(clippy::cast_precision_loss)]

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::vectortile;
use crate::{Error, Result};

/// A value an expression evaluates to, or a literal holds: what JSON can say.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    List(Vec<Value>),
}

impl Value {
    /// The value as a number, or `None` when it is not one.
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(number) => Some(*number),
            _ => None,
        }
    }

    /// The value as a string, or `None` when it is not one.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(string) => Some(string),
            _ => None,
        }
    }

    /// The value as a boolean, or `None` when it is not one.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(boolean) => Some(*boolean),
            _ => None,
        }
    }

    /// The value written as text, the way the demand analysis records the literals an
    /// attribute is compared against: a whole number without a decimal point, a string as
    /// it is.
    #[must_use]
    pub fn to_text(&self) -> String {
        match self {
            Value::Null => "null".to_owned(),
            Value::Bool(boolean) => boolean.to_string(),
            Value::Number(number) => number.to_string(),
            Value::String(string) => string.clone(),
            Value::List(list) => Json::from(Value::List(list.clone())).to_string(),
        }
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::Number(value)
    }
}

impl From<i32> for Value {
    fn from(value: i32) -> Self {
        Value::Number(f64::from(value))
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

impl From<Vec<Value>> for Value {
    fn from(value: Vec<Value>) -> Self {
        Value::List(value)
    }
}

impl From<&Json> for Value {
    fn from(json: &Json) -> Self {
        match json {
            Json::Null => Value::Null,
            Json::Bool(boolean) => Value::Bool(*boolean),
            Json::Number(number) => Value::Number(number.as_f64().unwrap_or(f64::NAN)),
            Json::String(string) => Value::String(string.clone()),
            Json::Array(array) => Value::List(array.iter().map(Value::from).collect()),
            Json::Object(_) => Value::String(json.to_string()),
        }
    }
}

impl From<Value> for Json {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Json::Null,
            Value::Bool(boolean) => Json::Bool(boolean),
            Value::Number(number) => number_to_json(number),
            Value::String(string) => Json::String(string),
            Value::List(list) => Json::Array(list.into_iter().map(Json::from).collect()),
        }
    }
}

/// A whole number is written without a decimal point, so that an expression read and
/// written back reads as it was written.
#[allow(clippy::cast_possible_truncation)]
fn number_to_json(number: f64) -> Json {
    if number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 {
        Json::from(number as i64)
    } else {
        Json::from(number)
    }
}

impl From<vectortile::Value> for Value {
    fn from(value: vectortile::Value) -> Self {
        Value::from(&value)
    }
}

impl From<&vectortile::Value> for Value {
    fn from(value: &vectortile::Value) -> Self {
        match value {
            vectortile::Value::String(string) => Value::String(string.clone()),
            vectortile::Value::Float(float) => Value::Number(f64::from(*float)),
            vectortile::Value::Double(double) => Value::Number(*double),
            vectortile::Value::Int(int) | vectortile::Value::Sint(int) => {
                Value::Number(*int as f64)
            }
            vectortile::Value::Uint(uint) => Value::Number(*uint as f64),
            vectortile::Value::Bool(boolean) => Value::Bool(*boolean),
        }
    }
}

impl From<vectortile::ValueRef<'_>> for Value {
    fn from(value: vectortile::ValueRef<'_>) -> Self {
        Value::from(&value.to_value())
    }
}

/// What an expression reads of a feature: its properties, and the type of its geometry.
///
/// Stated as a trait so that a feature decoded from a tile and one borrowed from its bytes
/// are evaluated by the same code, and so that a test needs no geometry to evaluate an
/// expression that reads none: `()` is a feature with nothing.
pub trait Properties {
    /// The value of a property, or `None` when the feature does not carry it.
    fn property(&self, key: &str) -> Option<Value>;

    /// The type of the geometry, in the specification's spelling: `Point`, `LineString`,
    /// `Polygon` or their multi forms.
    fn geometry_type(&self) -> Option<&'static str> {
        None
    }
}

impl Properties for () {
    fn property(&self, _: &str) -> Option<Value> {
        None
    }
}

impl Properties for vectortile::Feature {
    fn property(&self, key: &str) -> Option<Value> {
        self.tag(key).map(Value::from)
    }

    fn geometry_type(&self) -> Option<&'static str> {
        Some(geometry_type(&self.geometry))
    }
}

impl Properties for vectortile::FeatureRef<'_, '_> {
    fn property(&self, key: &str) -> Option<Value> {
        self.tag(key).map(Value::from)
    }

    fn geometry_type(&self) -> Option<&'static str> {
        self.geometry()
            .ok()
            .map(|geometry| geometry_type(&geometry))
    }
}

fn geometry_type(geometry: &geo::Geometry<f64>) -> &'static str {
    match geometry {
        geo::Geometry::Point(_) => "Point",
        geo::Geometry::Line(_) | geo::Geometry::LineString(_) => "LineString",
        geo::Geometry::Polygon(_) | geo::Geometry::Rect(_) | geo::Geometry::Triangle(_) => {
            "Polygon"
        }
        geo::Geometry::MultiPoint(_) => "MultiPoint",
        geo::Geometry::MultiLineString(_) => "MultiLineString",
        geo::Geometry::MultiPolygon(_) => "MultiPolygon",
        geo::Geometry::GeometryCollection(_) => "GeometryCollection",
    }
}

/// An expression of the style specification.
///
/// Reads as JSON with [`parse`](Self::parse) or [`from_json`](Self::from_json), and through
/// serde; writes back with [`to_json`](Self::to_json). A literal number, string or boolean
/// is an expression of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Json", into = "Json")]
pub enum Expression {
    Literal(Value),
    /// The element of a list at an index.
    At(usize, Box<Expression>),
    /// The value of a property.
    Get(String),
    /// Whether a property is present.
    Has(String),
    /// Whether the needle appears in the haystack, which is a list or a string.
    In(Box<Expression>, Box<Expression>),
    /// Where a value appears in a list or a string, or -1.
    IndexOf(Value, Box<Expression>),
    /// The length of a string or a list.
    Length(Box<Expression>),
    /// A part of a string or a list, from a start index to an end one.
    Slice(Box<Expression>, Box<Expression>, Option<Box<Expression>>),
    Not(Box<Expression>),
    NotEqual(Box<Expression>, Box<Expression>),
    Less(Box<Expression>, Box<Expression>),
    LessOrEqual(Box<Expression>, Box<Expression>),
    Equal(Box<Expression>, Box<Expression>),
    Greater(Box<Expression>, Box<Expression>),
    GreaterOrEqual(Box<Expression>, Box<Expression>),
    All(Vec<Expression>),
    Any(Vec<Expression>),
    /// The output of the first branch whose condition holds, or the fallback.
    Case {
        branches: Vec<(Expression, Expression)>,
        fallback: Box<Expression>,
    },
    /// The first value that is not null.
    Coalesce(Vec<Expression>),
    /// The output of the first label the input equals, or is among, or the fallback.
    Match {
        input: Box<Expression>,
        cases: Vec<(Expression, Expression)>,
        fallback: Box<Expression>,
    },
    Within(Box<Expression>),
    GeometryType,
    /// The zoom of the map. It is a property of the viewport rather than of a feature, so
    /// it cannot be evaluated against one; it is here so that zoom driven expressions keep
    /// their shape when a style is read as data.
    Zoom,
    /// Interpolates between the stops surrounding the input: the interpolation, the input,
    /// and stops alternating between an input value and an output value.
    Interpolate(Box<Expression>, Box<Expression>, Vec<Expression>),
    /// A piecewise constant function of the input: the input, the output below the first
    /// stop, and stops alternating between an input value and the output from it onwards.
    Step(Box<Expression>, Box<Expression>, Vec<Expression>),
    /// An operator this crate does not model, kept with its arguments.
    Unknown(String, Vec<Expression>),
}

impl Expression {
    /// The operator, as the specification names it.
    #[must_use]
    pub fn name(&self) -> &str {
        match self {
            Expression::Literal(_) => "literal",
            Expression::At(..) => "at",
            Expression::Get(_) => "get",
            Expression::Has(_) => "has",
            Expression::In(..) => "in",
            Expression::IndexOf(..) => "index-of",
            Expression::Length(_) => "length",
            Expression::Slice(..) => "slice",
            Expression::Not(_) => "!",
            Expression::NotEqual(..) => "!=",
            Expression::Less(..) => "<",
            Expression::LessOrEqual(..) => "<=",
            Expression::Equal(..) => "==",
            Expression::Greater(..) => ">",
            Expression::GreaterOrEqual(..) => ">=",
            Expression::All(_) => "all",
            Expression::Any(_) => "any",
            Expression::Case { .. } => "case",
            Expression::Coalesce(_) => "coalesce",
            Expression::Match { .. } => "match",
            Expression::Within(_) => "within",
            Expression::GeometryType => "geometry-type",
            Expression::Zoom => "zoom",
            Expression::Interpolate(..) => "interpolate",
            Expression::Step(..) => "step",
            Expression::Unknown(name, _) => name,
        }
    }

    /// Reads an expression from its JSON text.
    ///
    /// # Errors
    ///
    /// [`Error::Json`] if the text is not JSON, and [`Error::Invalid`] if the JSON is not
    /// an expression: an object, or an operator missing its arguments.
    pub fn parse(json: &str) -> Result<Self> {
        Self::from_json(&serde_json::from_str(json)?)
    }

    /// Reads an expression from JSON: a scalar is a literal, an array names an operator,
    /// and an empty array -- a layer with no filter -- is a null literal. So is an array that
    /// starts with anything but a name, such as the lengths of a dash: a style is read for
    /// what its expressions ask of a feature, and that asks nothing.
    ///
    /// # Errors
    ///
    /// [`Error::Invalid`] if the JSON is not an expression.
    pub fn from_json(json: &Json) -> Result<Self> {
        let array = match json {
            Json::Array(array) => array,
            Json::Object(_) => {
                return Err(Error::invalid(
                    "an expression is an array or a scalar, not an object",
                ));
            }
            scalar => return Ok(Expression::Literal(Value::from(scalar))),
        };
        let Some(Json::String(name)) = array.first() else {
            return Ok(Expression::Literal(Value::Null));
        };
        let arguments = &array[1..];
        let argument = |index: usize| {
            arguments
                .get(index)
                .ok_or_else(|| Error::invalid(format!("{name} is missing argument {index}")))
        };
        let expression = |index: usize| Self::from_json(argument(index)?);
        let string = |index: usize| -> Result<String> {
            argument(index)?.as_str().map(str::to_owned).ok_or_else(|| {
                Error::invalid(format!("{name} expects a string as argument {index}"))
            })
        };
        let boxed = |index: usize| expression(index).map(Box::new);
        let rest = |from: usize| -> Result<Vec<Expression>> {
            arguments.iter().skip(from).map(Self::from_json).collect()
        };
        Ok(match name.as_str() {
            "literal" => Expression::Literal(Value::from(argument(0)?)),
            "at" => {
                let index = argument(0)?
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .ok_or_else(|| Error::invalid("at expects an index"))?;
                Expression::At(index, boxed(1)?)
            }
            "get" => Expression::Get(string(0)?),
            "has" => Expression::Has(string(0)?),
            // Names the attribute as a bare string, like has, so it has to be modelled:
            // left to the fallback the attribute would be read as a literal and the layer
            // would appear to read nothing.
            "!has" => Expression::Not(Box::new(Expression::Has(string(0)?))),
            "in" => Expression::In(boxed(0)?, boxed(1)?),
            "index-of" => Expression::IndexOf(Value::from(argument(0)?), boxed(1)?),
            "length" => Expression::Length(boxed(0)?),
            "slice" => Expression::Slice(
                boxed(0)?,
                boxed(1)?,
                arguments
                    .get(2)
                    .map(Self::from_json)
                    .transpose()?
                    .map(Box::new),
            ),
            "!" => Expression::Not(boxed(0)?),
            "!=" => Expression::NotEqual(boxed(0)?, boxed(1)?),
            "<" => Expression::Less(boxed(0)?, boxed(1)?),
            "<=" => Expression::LessOrEqual(boxed(0)?, boxed(1)?),
            "==" => Expression::Equal(boxed(0)?, boxed(1)?),
            ">" => Expression::Greater(boxed(0)?, boxed(1)?),
            ">=" => Expression::GreaterOrEqual(boxed(0)?, boxed(1)?),
            "all" => Expression::All(rest(0)?),
            "any" => Expression::Any(rest(0)?),
            "case" => Self::case(arguments)?,
            "coalesce" => Expression::Coalesce(rest(0)?),
            "match" => Self::matching(arguments)?,
            "within" => Expression::Within(boxed(0)?),
            "geometry-type" => Expression::GeometryType,
            "zoom" => Expression::Zoom,
            "interpolate" => Expression::Interpolate(boxed(0)?, boxed(1)?, rest(2)?),
            "step" => Expression::Step(boxed(0)?, boxed(1)?, rest(2)?),
            _ => Expression::Unknown(name.clone(), rest(0)?),
        })
    }

    /// `case`'s arguments: pairs of a condition and an output, then a fallback.
    fn case(arguments: &[Json]) -> Result<Self> {
        let (branches, [fallback]) = arguments.as_chunks::<2>() else {
            return Err(Error::invalid(
                "case expects pairs of a condition and an output, then a fallback",
            ));
        };
        Ok(Expression::Case {
            branches: branches
                .iter()
                .map(|[when, then]| Ok((Self::from_json(when)?, Self::from_json(then)?)))
                .collect::<Result<_>>()?,
            fallback: Box::new(Self::from_json(fallback)?),
        })
    }

    /// `match`'s arguments: an input, pairs of a label and an output, then a fallback.
    fn matching(arguments: &[Json]) -> Result<Self> {
        let shape = || {
            Error::invalid("match expects an input, pairs of a label and an output, and a fallback")
        };
        let [input, cases @ .., fallback] = arguments else {
            return Err(shape());
        };
        let (cases, []) = cases.as_chunks::<2>() else {
            return Err(shape());
        };
        Ok(Expression::Match {
            input: Box::new(Self::from_json(input)?),
            cases: cases
                .iter()
                .map(|[labels, output]| Ok((label(labels)?, Self::from_json(output)?)))
                .collect::<Result<_>>()?,
            fallback: Box::new(Self::from_json(fallback)?),
        })
    }

    /// Writes the expression as JSON, in the form it was read from: a scalar literal as
    /// the scalar, anything else as an array naming its operator.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let operation = |arguments: Vec<Json>| {
            let mut array = vec![Json::from(self.name())];
            array.extend(arguments);
            Json::Array(array)
        };
        let one = |expression: &Expression| vec![expression.to_json()];
        let two = |left: &Expression, right: &Expression| vec![left.to_json(), right.to_json()];
        let many = |expressions: &[Expression]| expressions.iter().map(Self::to_json).collect();
        match self {
            Expression::Literal(Value::List(list)) => {
                operation(vec![Json::from(Value::List(list.clone()))])
            }
            Expression::Literal(value) => Json::from(value.clone()),
            Expression::At(index, expression) => {
                operation(vec![Json::from(*index), expression.to_json()])
            }
            Expression::Get(key) | Expression::Has(key) => {
                operation(vec![Json::from(key.as_str())])
            }
            Expression::In(needle, haystack) => operation(two(needle, haystack)),
            Expression::IndexOf(value, expression) => {
                operation(vec![Json::from(value.clone()), expression.to_json()])
            }
            Expression::Length(expression)
            | Expression::Not(expression)
            | Expression::Within(expression) => operation(one(expression)),
            Expression::Slice(expression, start, end) => {
                let mut arguments = two(expression, start);
                arguments.extend(end.iter().map(|end| end.to_json()));
                operation(arguments)
            }
            Expression::NotEqual(left, right)
            | Expression::Less(left, right)
            | Expression::LessOrEqual(left, right)
            | Expression::Equal(left, right)
            | Expression::Greater(left, right)
            | Expression::GreaterOrEqual(left, right) => operation(two(left, right)),
            Expression::All(expressions)
            | Expression::Any(expressions)
            | Expression::Coalesce(expressions) => operation(many(expressions)),
            Expression::Case { branches, fallback } => {
                let mut arguments = Vec::new();
                for (condition, output) in branches {
                    arguments.push(condition.to_json());
                    arguments.push(output.to_json());
                }
                arguments.push(fallback.to_json());
                operation(arguments)
            }
            Expression::Match {
                input,
                cases,
                fallback,
            } => {
                let mut arguments = one(input);
                for (label, output) in cases {
                    arguments.push(match label {
                        Expression::Literal(value) => Json::from(value.clone()),
                        other => other.to_json(),
                    });
                    arguments.push(output.to_json());
                }
                arguments.push(fallback.to_json());
                operation(arguments)
            }
            Expression::GeometryType | Expression::Zoom => operation(vec![]),
            Expression::Interpolate(interpolation, input, stops) => {
                let mut arguments = two(interpolation, input);
                arguments.extend(many(stops));
                operation(arguments)
            }
            Expression::Step(input, fallback, stops) => {
                let mut arguments = two(input, fallback);
                arguments.extend(many(stops));
                operation(arguments)
            }
            Expression::Unknown(_, arguments) => operation(many(arguments)),
        }
    }

    /// The sub expressions, for a traversal that does not enumerate the operators.
    #[must_use]
    pub fn arguments(&self) -> Vec<&Expression> {
        match self {
            Expression::Literal(_)
            | Expression::Get(_)
            | Expression::Has(_)
            | Expression::GeometryType
            | Expression::Zoom => vec![],
            Expression::At(_, expression)
            | Expression::IndexOf(_, expression)
            | Expression::Length(expression)
            | Expression::Not(expression)
            | Expression::Within(expression) => vec![expression],
            Expression::Slice(expression, start, end) => {
                let mut arguments = vec![&**expression, &**start];
                arguments.extend(end.iter().map(|end| &**end));
                arguments
            }
            Expression::In(left, right)
            | Expression::NotEqual(left, right)
            | Expression::Less(left, right)
            | Expression::LessOrEqual(left, right)
            | Expression::Equal(left, right)
            | Expression::Greater(left, right)
            | Expression::GreaterOrEqual(left, right) => vec![left, right],
            Expression::All(expressions)
            | Expression::Any(expressions)
            | Expression::Coalesce(expressions)
            | Expression::Unknown(_, expressions) => expressions.iter().collect(),
            Expression::Case { branches, fallback } => {
                let mut arguments = Vec::new();
                for (condition, output) in branches {
                    arguments.push(condition);
                    arguments.push(output);
                }
                arguments.push(fallback);
                arguments
            }
            Expression::Match {
                input,
                cases,
                fallback,
            } => {
                let mut arguments = vec![&**input];
                for (label, output) in cases {
                    arguments.push(label);
                    arguments.push(output);
                }
                arguments.push(fallback);
                arguments
            }
            Expression::Interpolate(interpolation, input, stops) => {
                let mut arguments = vec![&**interpolation, &**input];
                arguments.extend(stops);
                arguments
            }
            Expression::Step(input, fallback, stops) => {
                let mut arguments = vec![&**input, &**fallback];
                arguments.extend(stops);
                arguments
            }
        }
    }

    /// Evaluates the expression against a feature.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for an expression that reads the zoom, one this crate does not
    /// model, or an operator handed a value of the wrong type: a `!` of a string, a `<` of
    /// a list.
    #[expect(clippy::too_many_lines, reason = "one arm per operator")]
    pub fn evaluate(&self, feature: &dyn Properties) -> Result<Value> {
        Ok(match self {
            Expression::Literal(value) => value.clone(),
            Expression::At(index, expression) => match expression.evaluate(feature)? {
                Value::List(list) => list.get(*index).cloned().unwrap_or_default(),
                _ => Value::Null,
            },
            Expression::Get(key) => feature.property(key).unwrap_or_default(),
            Expression::Has(key) => Value::Bool(
                feature
                    .property(key)
                    .is_some_and(|value| value != Value::Null),
            ),
            Expression::In(needle, haystack) => {
                let needle = needle.evaluate(feature)?;
                Value::Bool(match haystack.evaluate(feature)? {
                    Value::List(list) => list.contains(&needle),
                    Value::String(string) => match needle {
                        Value::Null => false,
                        needle => string.contains(&needle.to_text()),
                    },
                    _ => false,
                })
            }
            Expression::IndexOf(value, expression) => {
                let index = match expression.evaluate(feature)? {
                    Value::List(list) => list.iter().position(|element| element == value),
                    Value::String(string) => string
                        .find(&value.to_text())
                        .map(|byte| string[..byte].chars().count()),
                    _ => None,
                };
                Value::Number(index.map_or(-1.0, |index| index as f64))
            }
            Expression::Length(expression) => {
                Value::Number(match expression.evaluate(feature)? {
                    Value::String(string) => string.chars().count() as f64,
                    Value::List(list) => list.len() as f64,
                    _ => -1.0,
                })
            }
            Expression::Slice(expression, start, end) => {
                let start = index(&start.evaluate(feature)?)?;
                let end = end.as_ref().map(|end| end.evaluate(feature)).transpose()?;
                match expression.evaluate(feature)? {
                    Value::String(string) => {
                        let end = end.map_or(Ok(string.chars().count()), |end| index(&end))?;
                        Value::String(string.chars().take(end).skip(start).collect())
                    }
                    Value::List(list) => {
                        let end = end.map_or(Ok(list.len()), |end| index(&end))?;
                        Value::List(list.into_iter().take(end).skip(start).collect())
                    }
                    _ => Value::List(vec![]),
                }
            }
            Expression::Not(expression) => Value::Bool(!truth(&expression.evaluate(feature)?)?),
            Expression::NotEqual(left, right) => {
                Value::Bool(left.evaluate(feature)? != right.evaluate(feature)?)
            }
            Expression::Equal(left, right) => {
                Value::Bool(left.evaluate(feature)? == right.evaluate(feature)?)
            }
            Expression::Less(left, right) => Value::Bool(compare(left, right, feature)?.is_lt()),
            Expression::LessOrEqual(left, right) => {
                Value::Bool(compare(left, right, feature)?.is_le())
            }
            Expression::Greater(left, right) => Value::Bool(compare(left, right, feature)?.is_gt()),
            Expression::GreaterOrEqual(left, right) => {
                Value::Bool(compare(left, right, feature)?.is_ge())
            }
            Expression::All(expressions) => {
                for expression in expressions {
                    if !truth(&expression.evaluate(feature)?)? {
                        return Ok(Value::Bool(false));
                    }
                }
                Value::Bool(true)
            }
            Expression::Any(expressions) => {
                for expression in expressions {
                    if truth(&expression.evaluate(feature)?)? {
                        return Ok(Value::Bool(true));
                    }
                }
                Value::Bool(false)
            }
            Expression::Case { branches, fallback } => {
                for (condition, output) in branches {
                    if truth(&condition.evaluate(feature)?)? {
                        return output.evaluate(feature);
                    }
                }
                fallback.evaluate(feature)?
            }
            Expression::Coalesce(expressions) => {
                for expression in expressions {
                    let value = expression.evaluate(feature)?;
                    if value != Value::Null {
                        return Ok(value);
                    }
                }
                Value::Null
            }
            Expression::Match {
                input,
                cases,
                fallback,
            } => {
                let input = input.evaluate(feature)?;
                for (label, output) in cases {
                    let matched = match label.evaluate(feature)? {
                        Value::List(labels) => labels.contains(&input),
                        label => label == input,
                    };
                    if matched {
                        return output.evaluate(feature);
                    }
                }
                fallback.evaluate(feature)?
            }
            Expression::GeometryType => {
                Value::String(feature.geometry_type().unwrap_or("Unknown").to_owned())
            }
            Expression::Within(_)
            | Expression::Zoom
            | Expression::Interpolate(..)
            | Expression::Step(..)
            | Expression::Unknown(..) => {
                return Err(Error::Unsupported(self.name().to_owned()));
            }
        })
    }

    /// Evaluates the expression as a filter: whether the feature passes it.
    ///
    /// # Errors
    ///
    /// As [`evaluate`](Self::evaluate), and [`Error::Unsupported`] if the expression does
    /// not evaluate to a boolean.
    pub fn matches(&self, feature: &dyn Properties) -> Result<bool> {
        truth(&self.evaluate(feature)?)
    }
}

/// A label of a match: a scalar, or a list of scalars any of which matches.
fn label(json: &Json) -> Result<Expression> {
    match json {
        Json::Array(array) if array.iter().all(|element| !element.is_array()) => {
            Ok(Expression::Literal(Value::from(json)))
        }
        other => Expression::from_json(other),
    }
}

fn truth(value: &Value) -> Result<bool> {
    value
        .as_bool()
        .ok_or_else(|| Error::Unsupported(format!("expected a boolean, got {}", value.to_text())))
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn index(value: &Value) -> Result<usize> {
    value
        .as_number()
        .filter(|number| *number >= 0.0)
        .map(|number| number as usize)
        .ok_or_else(|| Error::Unsupported(format!("expected an index, got {}", value.to_text())))
}

fn compare(
    left: &Expression,
    right: &Expression,
    feature: &dyn Properties,
) -> Result<std::cmp::Ordering> {
    let (left, right) = (left.evaluate(feature)?, right.evaluate(feature)?);
    match (&left, &right) {
        (Value::Number(left), Value::Number(right)) => Ok(left.total_cmp(right)),
        (Value::String(left), Value::String(right)) => Ok(left.cmp(right)),
        _ => Err(Error::Unsupported(format!(
            "cannot compare {} with {}",
            left.to_text(),
            right.to_text()
        ))),
    }
}

impl TryFrom<Json> for Expression {
    type Error = Error;

    fn try_from(json: Json) -> Result<Self> {
        Self::from_json(&json)
    }
}

impl From<Expression> for Json {
    fn from(expression: Expression) -> Self {
        expression.to_json()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(json: &str) -> Expression {
        Expression::parse(json).unwrap()
    }

    fn eval(json: &str) -> Value {
        read(json).evaluate(&()).unwrap()
    }

    struct Tagged(Vec<(&'static str, &'static str)>);

    impl Properties for Tagged {
        fn property(&self, key: &str) -> Option<Value> {
            self.0
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, value)| Value::from(*value))
        }
    }

    #[test]
    fn literals() {
        assert_eq!(eval("1"), Value::Number(1.0));
        assert_eq!(eval("\"value\""), Value::from("value"));
        assert_eq!(
            eval("[\"literal\", [0, 1]]"),
            Value::List(vec![0.into(), 1.into()])
        );
    }

    #[test]
    fn at() {
        let list = "[\"literal\", [0, 1, 2]]";
        assert_eq!(eval(&format!("[\"at\", 0, {list}]")), Value::Number(0.0));
        assert_eq!(eval(&format!("[\"at\", 2, {list}]")), Value::Number(2.0));
        assert_eq!(eval(&format!("[\"at\", 3, {list}]")), Value::Null);
    }

    #[test]
    fn get_and_has() {
        let feature = Tagged(vec![("key", "value")]);
        assert_eq!(
            read("[\"get\", \"key\"]").evaluate(&feature).unwrap(),
            Value::from("value")
        );
        assert_eq!(
            read("[\"get\", \"other\"]").evaluate(&feature).unwrap(),
            Value::Null
        );
        assert_eq!(
            read("[\"has\", \"key\"]").evaluate(&feature).unwrap(),
            Value::Bool(true)
        );
        assert_eq!(
            read("[\"has\", \"other\"]").evaluate(&feature).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            read("[\"!has\", \"key\"]").evaluate(&feature).unwrap(),
            Value::Bool(false)
        );
        assert_eq!(
            read("[\"!has\", \"other\"]").evaluate(&feature).unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn membership() {
        assert_eq!(
            eval("[\"in\", 1, [\"literal\", [0, 1, 2]]]"),
            Value::Bool(true)
        );
        assert_eq!(
            eval("[\"in\", 3, [\"literal\", [0, 1, 2]]]"),
            Value::Bool(false)
        );
        assert_eq!(eval("[\"in\", \"bar\", \"foobar\"]"), Value::Bool(true));
        assert_eq!(eval("[\"in\", \"baz\", \"foobar\"]"), Value::Bool(false));
        assert_eq!(
            eval("[\"index-of\", 2, [\"literal\", [0, 1, 2]]]"),
            Value::Number(2.0)
        );
        assert_eq!(
            eval("[\"index-of\", 3, [\"literal\", [0, 1, 2]]]"),
            Value::Number(-1.0)
        );
        assert_eq!(
            eval("[\"index-of\", \"bar\", \"foobar\"]"),
            Value::Number(3.0)
        );
    }

    #[test]
    fn length_and_slice() {
        assert_eq!(
            eval("[\"length\", [\"literal\", [0, 1, 2]]]"),
            Value::Number(3.0)
        );
        assert_eq!(eval("[\"length\", \"foo\"]"), Value::Number(3.0));
        assert_eq!(eval("[\"length\", 1]"), Value::Number(-1.0));
        assert_eq!(eval("[\"slice\", \"foobar\", 3]"), Value::from("bar"));
        assert_eq!(eval("[\"slice\", \"foobar\", 0, 3]"), Value::from("foo"));
        assert_eq!(
            eval("[\"slice\", [\"literal\", [0, 1, 2]], 1]"),
            Value::List(vec![1.into(), 2.into()])
        );
    }

    #[test]
    fn logic() {
        assert_eq!(eval("[\"!\", false]"), Value::Bool(true));
        assert_eq!(eval("[\"!=\", 1, 2]"), Value::Bool(true));
        assert_eq!(eval("[\"==\", 1, 1]"), Value::Bool(true));
        assert_eq!(eval("[\"<\", 1, 2]"), Value::Bool(true));
        assert_eq!(eval("[\"<=\", 1, 1]"), Value::Bool(true));
        assert_eq!(eval("[\">\", 1, 2]"), Value::Bool(false));
        assert_eq!(eval("[\">=\", 1, 2]"), Value::Bool(false));
        assert_eq!(eval("[\"all\", true, false]"), Value::Bool(false));
        assert_eq!(eval("[\"all\"]"), Value::Bool(true));
        assert_eq!(eval("[\"any\", true, false]"), Value::Bool(true));
        assert_eq!(eval("[\"any\"]"), Value::Bool(false));
        assert!(read("[\"!\", \"text\"]").evaluate(&()).is_err());
    }

    #[test]
    fn branches() {
        assert_eq!(
            eval("[\"case\", false, \"a\", true, \"b\", \"c\"]"),
            Value::from("b")
        );
        assert_eq!(eval("[\"case\", false, \"a\", \"c\"]"), Value::from("c"));
        assert_eq!(eval("[\"coalesce\", null, \"a\", \"b\"]"), Value::from("a"));
        assert_eq!(eval("[\"coalesce\"]"), Value::Null);
        let m = |input: &str| {
            eval(&format!(
                "[\"match\", \"{input}\", \"foo\", 1, [\"bar\", \"baz\"], 2, 3]"
            ))
        };
        assert_eq!(m("foo"), Value::Number(1.0));
        assert_eq!(m("baz"), Value::Number(2.0));
        assert_eq!(m("qux"), Value::Number(3.0));
    }

    /// A `case` or `match` whose arguments do not fall into its pairs and fallback is
    /// refused when read, not misread as some other split.
    #[test]
    fn refuses_branches_of_the_wrong_shape() {
        assert_eq!(eval("[\"case\", \"c\"]"), Value::from("c"));
        assert_eq!(eval("[\"match\", \"x\", \"c\"]"), Value::from("c"));
        for json in [
            "[\"case\"]",
            "[\"case\", true, \"a\"]",
            "[\"match\"]",
            "[\"match\", \"x\"]",
            "[\"match\", \"x\", \"a\", 1]",
        ] {
            assert!(Expression::parse(json).is_err(), "{json} was read");
        }
    }

    /// An operator outside what is modelled is kept with its arguments, so a traversal can
    /// still descend through it, and only evaluating it is refused.
    #[test]
    fn keeps_an_unknown_operator() {
        let expression = read("[\"to-number\", [\"get\", \"population\"], 0]");
        assert_eq!(expression.name(), "to-number");
        assert_eq!(
            expression.arguments()[0],
            &Expression::Get("population".into())
        );
        assert!(matches!(
            expression.evaluate(&()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn an_empty_array_is_no_filter() {
        assert_eq!(read("[]"), Expression::Literal(Value::Null));
    }

    #[test]
    fn keeps_the_shape_of_zoom_driven_expressions() {
        assert_eq!(read("[\"zoom\"]"), Expression::Zoom);
        let Expression::Interpolate(_, input, stops) =
            read("[\"interpolate\", [\"linear\"], [\"zoom\"], 13, 0, 13.5, 1]")
        else {
            panic!("not an interpolation")
        };
        assert_eq!(*input, Expression::Zoom);
        assert_eq!(stops.len(), 4);
        let Expression::Step(input, fallback, stops) = read("[\"step\", [\"zoom\"], 0, 15, 10]")
        else {
            panic!("not a step")
        };
        assert_eq!(*input, Expression::Zoom);
        assert_eq!(*fallback, Expression::Literal(Value::Number(0.0)));
        assert_eq!(stops.len(), 2);
    }

    #[test]
    fn writes_back_what_it_read() {
        for json in [
            "[\"any\",[\"has\",\"a\"],[\"has\",\"b\"]]",
            "[\"interpolate\",[\"linear\"],[\"zoom\"],13,0,13.5,1]",
            "[\"match\",[\"get\",\"k\"],\"a\",1,[\"b\",\"c\"],2,3]",
            "[\"case\",[\"has\",\"a\"],1,2]",
            "[\"in\",[\"get\",\"k\"],[\"literal\",[\"a\",\"b\"]]]",
            "[\"!has\",\"a\"]",
            "[\"to-number\",[\"get\",\"a\"],0]",
            "\"text\"",
            "3",
        ] {
            let written = read(json).to_json().to_string();
            let expected = if json == "[\"!has\",\"a\"]" {
                "[\"!\",[\"has\",\"a\"]]".to_owned()
            } else {
                json.to_owned()
            };
            assert_eq!(written, expected);
        }
    }

    #[test]
    fn serde_reads_and_writes_expressions() {
        let expression: Expression = serde_json::from_str("[\"has\",\"a\"]").unwrap();
        assert_eq!(expression, Expression::Has("a".into()));
        assert_eq!(
            serde_json::to_string(&expression).unwrap(),
            "[\"has\",\"a\"]"
        );
    }
}
