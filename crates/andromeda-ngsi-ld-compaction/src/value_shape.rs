//! What term selection reads off a value, and the key a selected term is
//! remembered by.
//!
//! IRI compaction selects a property's term from the value written under it
//! (JSON-LD 1.1 API section 6.2.2): whether it is a node, a value object, a
//! list or the empty array; a value object's `@type`, `@language` and
//! `@direction`; the type and language a list's items have in common; and of a
//! node's `@id` only whether it compacts to a term whose IRI mapping is that
//! `@id`. The library reads exactly these features off the hint it is given,
//! and nothing else of the value, so two values of one [`Shape`] select the
//! same term for one property under one context, and the walk remembers the
//! term by its shape.
//!
//! A list whose items all have one shape selects as a list of that one item:
//! the common type and language of equal items are those of the first. A list
//! of mixed shapes is not remembered. No value the walk writes carries an
//! `@index` (the model holds none), so a shape holds no `@index` part and no
//! indexed value is ever selected through it.

use crate::{
    expanded_item::{date_time_kind, value_kind},
    node_target::NodeTarget,
    reserved_terms::reserved,
    undecidable::Undecidable,
};
use andromeda_ngsi_ld_vocabulary::expanded::classes;
use jsonld::{
    BlankIdBuf,
    Direction,
    IriBuf,
    Value,
    compaction::{ValueHint, ValueKind},
    syntax::LenientLangTag,
};
use strum::EnumCount;

/// One value the walk asks term selection about.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ValueShape<'v> {
    /// A node object, with its `@id` when it has one.
    Node(Option<&'v NodeTarget>),
    /// The empty array of a property holding no value.
    EmptyArray,
    /// A value object.
    Value(&'v Value<IriBuf>),
    /// A value object of the NGSI-LD `DateTime` datatype.
    DateTime,
    /// A `@json` value object.
    Json,
    /// A list object, by the kinds of its items.
    List(&'v [ValueKind<'v, IriBuf, BlankIdBuf>]),
}

impl<'v> ValueShape<'v> {
    /// The hint the library selects a term from.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::UnrepresentableValue`] for a node whose `@id`
    /// is no node identifier.
    pub(crate) fn hint(self) -> Result<ValueHint<'v, IriBuf, BlankIdBuf>, Undecidable> {
        let kind = match self {
            ValueShape::Node(None) => ValueKind::Node { id: None },
            ValueShape::Node(Some(target)) => ValueKind::Node {
                id: Some(target.id().ok_or(Undecidable::UnrepresentableValue)?),
            },
            ValueShape::EmptyArray => ValueKind::EmptyArray,
            ValueShape::Value(value) => value_kind(value),
            ValueShape::DateTime => date_time_kind(),
            ValueShape::Json => ValueKind::Json,
            ValueShape::List(items) => ValueKind::List(items),
        };
        Ok(ValueHint::new(kind))
    }

    /// The shape the value selects by, the identity of a node's `@id` read
    /// by `identity`; `None` when no remembered term may stand for the value:
    /// a list of mixed shapes, or an `@id` whose identity only the library
    /// can tell.
    pub(crate) fn shape(self, identity: impl FnOnce(&NodeTarget) -> Option<NodeIdentity>) -> Option<Shape<&'v str>> {
        match self {
            ValueShape::Node(None) | ValueShape::EmptyArray => Some(Shape::Node(NodeIdentity::WithoutId)),
            ValueShape::Node(Some(target)) => identity(target).map(Shape::Node),
            ValueShape::Value(value) => Some(match value {
                Value::Literal(_, datatype) => Shape::Literal(datatype.as_ref().map(IriBuf::as_str)),
                Value::LangString(string) => Shape::LangString(string.language().map(LenientLangTag::as_str), string.direction()),
                Value::Json(_) => Shape::Json,
            }),
            ValueShape::DateTime => Some(Shape::Literal(Some(reserved().date_time.as_str()))),
            ValueShape::Json => Some(Shape::Json),
            ValueShape::List(items) => list_shape(items),
        }
    }
}

/// The shape of a list: the one shape its items share, or the empty list.
fn list_shape<'v>(items: &'v [ValueKind<'v, IriBuf, BlankIdBuf>]) -> Option<Shape<&'v str>> {
    let mut shapes = items.iter().map(item_shape);
    let Some(first) = shapes.next() else {
        return Some(Shape::EmptyList);
    };
    shapes.all(|shape| shape == first).then_some(Shape::List(first))
}

/// What term selection reads off one item of a list.
fn item_shape<'v>(kind: &ValueKind<'v, IriBuf, BlankIdBuf>) -> ItemShape<&'v str> {
    match *kind {
        ValueKind::Literal { datatype } => ItemShape::Literal(datatype.map(IriBuf::as_str)),
        ValueKind::LangString { language, direction } => ItemShape::LangString(language.map(LenientLangTag::as_str), direction),
        ValueKind::Json => ItemShape::Json,
        ValueKind::Node { .. } | ValueKind::Graph { .. } | ValueKind::List(_) | ValueKind::EmptyArray => ItemShape::NonValue,
    }
}

/// What term selection reads off a node's `@id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum NodeIdentity {
    /// A node without `@id`, or the empty array, which selects as one.
    WithoutId,
    /// A node whose `@id` compacts to a term whose IRI mapping is that `@id`.
    IdIsTerm,
    /// A node whose `@id` compacts to no such term.
    IdIsNotTerm,
}

/// What term selection reads off a value, its IRIs and language tags held as
/// `S`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Shape<S> {
    /// A node object.
    Node(NodeIdentity),
    /// A value object with neither language nor direction, by its `@type`.
    Literal(Option<S>),
    /// A string with a language, a direction or both.
    LangString(Option<S>, Option<Direction>),
    /// A `@json` value object.
    Json,
    /// A list object without items.
    EmptyList,
    /// A list object whose items all have one shape.
    List(ItemShape<S>),
}

/// What term selection reads off an item of a list: its features when it is a
/// value object, and only that it is none otherwise.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ItemShape<S> {
    /// A node or a list.
    NonValue,
    /// A value object with neither language nor direction, by its `@type`.
    Literal(Option<S>),
    /// A string with a language, a direction or both.
    LangString(Option<S>, Option<Direction>),
    /// A `@json` value object.
    Json,
}

impl Shape<&str> {
    /// The shape, its texts copied to be kept as a key.
    pub(crate) fn into_key(self) -> Shape<Box<str>> {
        match self {
            Shape::Node(identity) => Shape::Node(identity),
            Shape::Literal(datatype) => Shape::Literal(datatype.map(Box::from)),
            Shape::LangString(language, direction) => Shape::LangString(language.map(Box::from), direction),
            Shape::Json => Shape::Json,
            Shape::EmptyList => Shape::EmptyList,
            Shape::List(item) => Shape::List(match item {
                ItemShape::NonValue => ItemShape::NonValue,
                ItemShape::Literal(datatype) => ItemShape::Literal(datatype.map(Box::from)),
                ItemShape::LangString(language, direction) => ItemShape::LangString(language.map(Box::from), direction),
                ItemShape::Json => ItemShape::Json,
            }),
        }
    }
}

impl Shape<Box<str>> {
    /// The key, borrowed to be compared with a shape.
    pub(crate) fn as_borrowed(&self) -> Shape<&str> {
        match self {
            Shape::Node(identity) => Shape::Node(*identity),
            Shape::Literal(datatype) => Shape::Literal(datatype.as_deref()),
            Shape::LangString(language, direction) => Shape::LangString(language.as_deref(), *direction),
            Shape::Json => Shape::Json,
            Shape::EmptyList => Shape::EmptyList,
            Shape::List(item) => Shape::List(match item {
                ItemShape::NonValue => ItemShape::NonValue,
                ItemShape::Literal(datatype) => ItemShape::Literal(datatype.as_deref()),
                ItemShape::LangString(language, direction) => ItemShape::LangString(language.as_deref(), *direction),
                ItemShape::Json => ItemShape::Json,
            }),
        }
    }
}

/// The shapes the walk writes the members NGSI-LD reserves with, each
/// remembered in a cell of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, EnumCount)]
pub(crate) enum ShapeClass {
    /// A node without `@id`: an attribute instance, a geometry, a structured
    /// value, and the empty array.
    NodeWithoutId,
    /// A node reference whose `@id` is a term.
    NodeIdIsTerm,
    /// A node reference whose `@id` is no term: a Relationship object, a
    /// `datasetId`, an `objectType` the context does not name.
    NodeIdIsNotTerm,
    /// A number, boolean or string without datatype.
    PlainLiteral,
    /// A clause 4.8 or 4.22 time, typed `DateTime`.
    DateTimeLiteral,
    /// A `@json` literal.
    Json,
    /// A list of plain literals: the ordinates of a Point, a `bbox`.
    ListOfPlainLiterals,
    /// A list of nodes or lists: the coordinates of every other geometry.
    ListOfNonValues,
}

impl ShapeClass {
    /// The class of `shape`, or `None` for a shape kept by its texts.
    pub(crate) fn of(shape: Shape<&str>) -> Option<ShapeClass> {
        match shape {
            Shape::Node(NodeIdentity::WithoutId) => Some(ShapeClass::NodeWithoutId),
            Shape::Node(NodeIdentity::IdIsTerm) => Some(ShapeClass::NodeIdIsTerm),
            Shape::Node(NodeIdentity::IdIsNotTerm) => Some(ShapeClass::NodeIdIsNotTerm),
            Shape::Literal(None) => Some(ShapeClass::PlainLiteral),
            Shape::Literal(Some(datatype)) => (datatype == classes::DATE_TIME.as_str()).then_some(ShapeClass::DateTimeLiteral),
            Shape::Json => Some(ShapeClass::Json),
            Shape::List(ItemShape::Literal(None)) => Some(ShapeClass::ListOfPlainLiterals),
            Shape::List(ItemShape::NonValue) => Some(ShapeClass::ListOfNonValues),
            Shape::LangString(..) | Shape::EmptyList | Shape::List(ItemShape::Literal(Some(_)) | ItemShape::LangString(..) | ItemShape::Json) => None,
        }
    }

    /// The position of the class in a table of every class.
    pub(crate) const fn slot(self) -> usize {
        self as usize
    }
}
