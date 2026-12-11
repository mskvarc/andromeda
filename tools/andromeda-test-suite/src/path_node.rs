//! The owned JSON tree a `JSONPath` query runs over.
//!
//! `jsonpath-rust` queries any type that implements its `Queryable` trait, which asks for arrays as `&Vec<Self>`, so
//! it cannot run over a `sonic_rs::Value`. A body is read into a `sonic_rs::Value` that keeps number spellings and
//! from there into this tree, which keeps members in document order and every number as written: two nodes are equal
//! when they spell the same JSON, so `1.50` and `1.5` differ and `42` and `42.0` differ.

use crate::written_value::written_value;
use derive_more::From;
use indexmap::IndexMap;
use jsonpath_rust::query::queryable::Queryable;
use sonic_rs::{Error, JsonValueTrait, Value, ValueRef};
use std::fmt;

/// One number as the document spells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NumberSpelling(String);

impl NumberSpelling {
    /// The spelling.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One node of a JSON document.
#[derive(Clone, Debug, Default, PartialEq, From)]
pub enum PathNode {
    /// `null`.
    #[default]
    #[from(skip)]
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number, as spelled.
    Number(NumberSpelling),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<PathNode>),
    /// An object, its members in document order.
    Object(IndexMap<String, PathNode>),
}

impl PathNode {
    /// The tree of the JSON `body` holds, every number as written.
    ///
    /// # Errors
    ///
    /// Returns the reader's error when `body` is not exactly one JSON value.
    pub fn parse(body: &[u8]) -> Result<PathNode, Error> {
        written_value(body).map(|value| PathNode::from(&value))
    }

    /// The member `key` of an object.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&PathNode> {
        self.as_object().and_then(|members| members.get(key))
    }

    /// The text of a string.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            PathNode::String(text) => Some(text),
            PathNode::Null | PathNode::Bool(_) | PathNode::Number(_) | PathNode::Array(_) | PathNode::Object(_) => None,
        }
    }

    /// The items of an array.
    #[must_use]
    pub const fn as_array(&self) -> Option<&Vec<PathNode>> {
        match self {
            PathNode::Array(items) => Some(items),
            PathNode::Null | PathNode::Bool(_) | PathNode::Number(_) | PathNode::String(_) | PathNode::Object(_) => None,
        }
    }

    /// The members of an object.
    #[must_use]
    pub const fn as_object(&self) -> Option<&IndexMap<String, PathNode>> {
        match self {
            PathNode::Object(members) => Some(members),
            PathNode::Null | PathNode::Bool(_) | PathNode::Number(_) | PathNode::String(_) | PathNode::Array(_) => None,
        }
    }

    /// A boolean.
    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            PathNode::Bool(flag) => Some(*flag),
            PathNode::Null | PathNode::Number(_) | PathNode::String(_) | PathNode::Array(_) | PathNode::Object(_) => None,
        }
    }

    /// A number spelled as an integer in the `i64` range.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            PathNode::Number(spelling) => spelling.as_str().parse().ok(),
            PathNode::Null | PathNode::Bool(_) | PathNode::String(_) | PathNode::Array(_) | PathNode::Object(_) => None,
        }
    }

    /// A number, integer or float, as a finite float.
    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            PathNode::Number(spelling) => spelling.as_str().parse::<f64>().ok().filter(|number| number.is_finite()),
            PathNode::Null | PathNode::Bool(_) | PathNode::String(_) | PathNode::Array(_) | PathNode::Object(_) => None,
        }
    }

    /// Whether the node is a number.
    #[must_use]
    pub const fn is_number(&self) -> bool {
        matches!(self, PathNode::Number(_))
    }

    /// Whether the node is a string.
    #[must_use]
    pub const fn is_string(&self) -> bool {
        matches!(self, PathNode::String(_))
    }

    /// Whether the node is an array.
    #[must_use]
    pub const fn is_array(&self) -> bool {
        matches!(self, PathNode::Array(_))
    }

    /// Whether the node is an object.
    #[must_use]
    pub const fn is_object(&self) -> bool {
        matches!(self, PathNode::Object(_))
    }
}

impl From<&Value> for PathNode {
    fn from(value: &Value) -> PathNode {
        if let Some(spelling) = value.as_raw_number() {
            return PathNode::Number(NumberSpelling(spelling.as_str().to_owned()));
        }
        match value.as_ref() {
            ValueRef::Null => PathNode::Null,
            ValueRef::Bool(flag) => PathNode::Bool(flag),
            ValueRef::Number(number) => PathNode::Number(NumberSpelling(number.to_string())),
            ValueRef::String(text) => PathNode::String(text.to_owned()),
            ValueRef::Array(items) => PathNode::Array(items.iter().map(PathNode::from).collect()),
            ValueRef::Object(members) => PathNode::Object(members.iter().map(|(name, member)| (name.to_owned(), PathNode::from(member))).collect()),
        }
    }
}

impl From<&str> for PathNode {
    fn from(text: &str) -> PathNode {
        PathNode::String(text.to_owned())
    }
}

impl From<i64> for PathNode {
    fn from(number: i64) -> PathNode {
        PathNode::Number(NumberSpelling(number.to_string()))
    }
}

/// `Queryable` requires an infallible conversion, so a float JSON cannot hold (NaN, infinity) becomes `null`.
impl From<f64> for PathNode {
    fn from(number: f64) -> PathNode {
        if number.is_finite() {
            PathNode::Number(NumberSpelling(number.to_string()))
        } else {
            PathNode::Null
        }
    }
}

/// No derive writes a node as JSON text, which a failed query quotes.
impl fmt::Display for PathNode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PathNode::Null => formatter.write_str("null"),
            PathNode::Bool(flag) => write!(formatter, "{flag}"),
            PathNode::Number(spelling) => formatter.write_str(spelling.as_str()),
            PathNode::String(text) => formatter.write_str(&sonic_rs::to_string(text).map_err(|_| fmt::Error)?),
            PathNode::Array(items) => {
                formatter.write_str("[")?;
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        formatter.write_str(",")?;
                    }
                    write!(formatter, "{item}")?;
                }
                formatter.write_str("]")
            }
            PathNode::Object(members) => {
                formatter.write_str("{")?;
                for (index, (name, member)) in members.iter().enumerate() {
                    if index > 0 {
                        formatter.write_str(",")?;
                    }
                    write!(formatter, "{}:{member}", sonic_rs::to_string(name).map_err(|_| fmt::Error)?)?;
                }
                formatter.write_str("}")
            }
        }
    }
}

impl Queryable for PathNode {
    fn get(&self, key: &str) -> Option<&PathNode> {
        PathNode::get(self, key)
    }

    fn as_array(&self) -> Option<&Vec<PathNode>> {
        PathNode::as_array(self)
    }

    fn as_object(&self) -> Option<Vec<(&str, &PathNode)>> {
        PathNode::as_object(self).map(|members| members.iter().map(|(name, member)| (name.as_str(), member)).collect())
    }

    fn as_str(&self) -> Option<&str> {
        PathNode::as_str(self)
    }

    fn as_i64(&self) -> Option<i64> {
        PathNode::as_i64(self)
    }

    fn as_f64(&self) -> Option<f64> {
        PathNode::as_f64(self)
    }

    fn as_bool(&self) -> Option<bool> {
        PathNode::as_bool(self)
    }

    fn null() -> PathNode {
        PathNode::Null
    }
}
