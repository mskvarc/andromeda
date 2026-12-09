//! Expanding one scalar under the term it is written under (JSON-LD 1.1
//! Value Expansion algorithm, section 5.3.2).

use crate::{
    decline::Decline,
    expanded_tree::{ExpandedItem, ExpandedNode, Scalar, ValueObject},
    term_scope::{TermScope, identifier_text},
};
use andromeda_ngsi_ld_entity::literal::Direction;
use andromeda_ngsi_ld_lexicon::time::rendering::instant_text;
use andromeda_ngsi_ld_representation::compact_node::{CompactNode, NodeShape, string_node::StringNode};
use chrono::{DateTime, Utc};
use compact_str::CompactString;
use jsonld::{Direction as JsonLdDirection, Nullable, Type};

/// Expand the scalar whose shape is `shape`, written under `property`.
///
/// # Errors
///
/// Declines a type mapping the algorithm refuses for a scalar.
pub(crate) fn expand_scalar<E, M>(scope: &TermScope<'_>, property: &str, shape: NodeShape<'_, E, M>) -> Result<ExpandedItem, Decline> {
    let definition = scope.definition(property);
    let type_mapping = definition.and_then(|definition| definition.typ());
    match (type_mapping, shape) {
        // An `@id`-typed term makes a string a node reference (step 1).
        (Some(Type::Id), NodeShape::String(text)) => Ok(node_reference(identifier_text(scope.expand_id(&text)?.as_ref()))),
        // A `@vocab`-typed term expands it with the vocabulary mapping (step 2).
        (Some(Type::Vocab), NodeShape::String(text)) => Ok(node_reference(identifier_text(scope.expand_vocab(&text)?.as_ref()))),
        (Some(Type::Iri(datatype)), shape) => Ok(ExpandedItem::Value(ValueObject {
            scalar: scalar(shape)?,
            datatype: Some(datatype.as_str().to_owned()),
            language: None,
            direction: None,
        })),
        (Some(Type::Json), _) => Err(Decline::MalformedJsonLd),
        (None | Some(Type::None), NodeShape::String(text)) => {
            // A string takes the term's language and direction, or the
            // context's defaults (steps 5 and 6).
            let language = match definition.and_then(|definition| definition.language()) {
                Some(Nullable::Some(tag)) => Some(tag.as_str().to_owned()),
                Some(Nullable::Null) => None,
                None => scope.default_language(),
            };
            let direction = match definition.and_then(|definition| definition.direction()) {
                Some(Nullable::Some(direction)) => Some(direction),
                Some(Nullable::Null) => None,
                None => scope.default_direction(),
            };
            Ok(ExpandedItem::Value(ValueObject {
                scalar: Scalar::String(CompactString::from(text)),
                datatype: None,
                language,
                direction: direction.map(direction_of),
            }))
        }
        (
            None | Some(Type::Id | Type::Vocab | Type::None),
            shape @ (NodeShape::Boolean(_) | NodeShape::Number(_) | NodeShape::Null | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_)),
        ) => scalar(shape).map(|scalar| ExpandedItem::Value(ValueObject::plain(scalar))),
    }
}

/// Expand the instant of an instant member of the typed model, written under
/// `property`. Under a datatype-typed term, as every time member of the core
/// context is, the value object holds the instant itself; under any other term
/// it expands as the string spelling it.
///
/// # Errors
///
/// Declines what expanding that string declines.
pub(crate) fn expand_instant(scope: &TermScope<'_>, property: &str, instant: DateTime<Utc>) -> Result<ExpandedItem, Decline> {
    match scope.definition(property).and_then(|definition| definition.typ()) {
        Some(Type::Iri(datatype)) => Ok(ExpandedItem::Value(ValueObject {
            scalar: Scalar::Instant(instant),
            datatype: Some(datatype.as_str().to_owned()),
            language: None,
            direction: None,
        })),
        Some(Type::Id | Type::Vocab | Type::Json | Type::None) | None => expand_scalar(scope, property, StringNode::new(&instant_text(instant)).walk()),
    }
}

/// The scalar of a JSON value; numbers keep the exact text they were written
/// with. A borrowed text of 24 bytes or fewer is copied inline, and an owned
/// text longer than that is taken over without a copy.
///
/// # Errors
///
/// Declines a value that is no scalar.
pub(crate) fn scalar<E, M>(shape: NodeShape<'_, E, M>) -> Result<Scalar, Decline> {
    match shape {
        NodeShape::Boolean(flag) => Ok(Scalar::Boolean(flag)),
        NodeShape::Number(text) => Ok(Scalar::Number(CompactString::from(text))),
        NodeShape::String(text) => Ok(Scalar::String(CompactString::from(text))),
        NodeShape::Null | NodeShape::Array(_) | NodeShape::Object(_) | NodeShape::Geometry(_) => Err(Decline::MalformedJsonLd),
    }
}

/// The node reference an `@id`- or `@vocab`-coerced string expands to.
fn node_reference(id: Option<String>) -> ExpandedItem {
    ExpandedItem::Node(ExpandedNode { id, ..ExpandedNode::default() })
}

/// The base direction in the model's terms.
pub(crate) const fn direction_of(direction: JsonLdDirection) -> Direction {
    match direction {
        JsonLdDirection::Ltr => Direction::Ltr,
        JsonLdDirection::Rtl => Direction::Rtl,
    }
}
