//! One item of an expanded property, in the shape compaction tells apart.
//!
//! Every array of an expanded document holds value objects, node objects
//! (node references among them) and list objects (JSON-LD 1.1 section 9).
//! Compaction selects a term per item from that shape and compacts the item by
//! it, so the walk first states what each piece of the model is in those
//! terms: a scalar becomes the library's own value object, an identifier its
//! own `@id`, and the larger nodes (attribute instances, geometries,
//! structured values) stay borrowed from the model and are walked in place.

use crate::{
    compacted::{Compacted, ProcessorCompacted},
    compacted_mode::CompactedMode,
    node_target::NodeTarget,
    reserved_terms::reserved,
    term_context::TermContext,
    undecidable::Undecidable,
};
use andromeda_json_literal::{JsonLiteral, processor_json::read_processor_json};
use andromeda_ngsi_ld_entity::{
    document::instance_document::InstanceDocument,
    expanded_value::{ExpandedValue, ValueNode},
    geometry_value::GeometryValue,
    instance::Instance,
    literal::{Direction as LiteralDirection, Literal as ModelLiteral, LiteralValue},
    value_mode::ValueMode,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, uri::Uri};
use andromeda_ngsi_ld_number::JsonNumber;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use jsonld::{
    BlankIdBuf,
    Direction,
    IriBuf,
    LangString,
    Value,
    compaction::ValueKind,
    object::Literal,
    syntax::{LenientLangTagBuf, NumberBuf},
};
use std::sync::Arc;

/// One stored attribute instance with the members it is written with.
pub(crate) struct StoredInstance<'a> {
    /// The instance.
    pub(crate) instance: &'a Instance,
    /// The `datasetId` it is held under.
    pub(crate) dataset_id: Option<&'a Identifier>,
    /// Whether its clause 4.8 `createdAt` and `modifiedAt` are written.
    pub(crate) system_times: SysAttrsInclusion,
}

/// One item of an expanded property.
pub(crate) enum ExpandedItem<'a, M: ValueMode> {
    /// A value object.
    Value(Value<IriBuf>),
    /// A value object of the NGSI-LD `DateTime` datatype (clause 4.6.3), held
    /// as its text: a clause 4.8 time, `observedAt`, `expiresAt`.
    DateTime(Arc<str>),
    /// A node reference: a node object holding only an `@id`.
    Reference(NodeTarget),
    /// A node reference to a URI the model holds typed, with the `@id` it
    /// stands for; written as that URI wherever it compacts to its own
    /// spelling.
    StoredReference(&'a Uri, NodeTarget),
    /// A node of a structured value, with its `@id` when it has one.
    Node(&'a ValueNode<M>, Option<NodeTarget>),
    /// A list object.
    List(Vec<ExpandedItem<'a, M>>),
    /// A stored attribute instance node.
    StoredInstance(StoredInstance<'a>),
    /// A written attribute instance node.
    WrittenInstance(&'a InstanceDocument),
    /// A geometry node of the `GeoJSON` vocabulary.
    Geometry(&'a GeometryValue),
    /// A `ListRelationship` item in its normalized spelling, a node holding
    /// one `hasObject` reference (clause 4.5.22.2).
    WrappedObject(&'a Uri),
}

impl<'a, M: CompactedMode> ExpandedItem<'a, M> {
    /// The item a model value stands for, its datatype read through `terms`.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::UnrepresentableValue`] for a value with no
    /// JSON-LD form the walk can build.
    pub(crate) fn of_value(value: &'a ExpandedValue<M>, terms: &TermContext) -> Result<ExpandedItem<'a, M>, Undecidable> {
        match value {
            ExpandedValue::Literal(literal) => literal_value(literal, terms).map(ExpandedItem::Value),
            ExpandedValue::Json(json) => json_value(json).map(ExpandedItem::Value),
            ExpandedValue::Node(node) => Ok(match node.id() {
                Some(id) if node.is_reference() => ExpandedItem::Reference(NodeTarget::of_node_id(id)),
                Some(id) => ExpandedItem::Node(node, Some(NodeTarget::of_node_id(id))),
                None => ExpandedItem::Node(node, None),
            }),
            ExpandedValue::List(items) => ExpandedItem::of_values(items, terms).map(ExpandedItem::List),
        }
    }

    /// The items of a run of model values.
    pub(crate) fn of_values(values: &'a [ExpandedValue<M>], terms: &TermContext) -> Result<Vec<ExpandedItem<'a, M>>, Undecidable> {
        values.iter().map(|value| ExpandedItem::of_value(value, terms)).collect()
    }

    /// A node reference to `uri`, which the model holds typed.
    pub(crate) fn stored_reference(uri: &'a Uri) -> ExpandedItem<'a, M> {
        ExpandedItem::StoredReference(uri, NodeTarget::stored(uri))
    }
}

impl<M: ValueMode> ExpandedItem<'_, M> {
    /// A plain string value object.
    pub(crate) fn text(text: &str) -> Self {
        ExpandedItem::Value(Value::Literal(Literal::String(text.into()), None))
    }

    /// A string value object in `language`.
    pub(crate) fn tagged_text(text: &str, language: &str) -> Self {
        let tagged = LangString::with_language(text.into(), LenientLangTagBuf::from(language.to_owned()));
        ExpandedItem::Value(Value::LangString(tagged))
    }

    /// A `@json` value object.
    ///
    /// # Errors
    ///
    /// Returns [`Undecidable::UnrepresentableValue`] for a literal the
    /// processor's JSON reader refuses.
    pub(crate) fn json(json: &JsonLiteral) -> Result<Self, Undecidable> {
        json_value(json).map(ExpandedItem::Value)
    }

    /// What term selection reads off the item as the item of a list (JSON-LD
    /// 1.1 API section 6.2.2): only whether it is a value object and, if so,
    /// its type, language and direction.
    pub(crate) fn kind(&self) -> ValueKind<'_, IriBuf, BlankIdBuf> {
        match self {
            ExpandedItem::Value(value) => value_kind(value),
            ExpandedItem::DateTime(_) => date_time_kind(),
            ExpandedItem::Reference(target) | ExpandedItem::StoredReference(_, target) => ValueKind::Node { id: target.id() },
            ExpandedItem::Node(_, target) => ValueKind::Node {
                id: target.as_ref().and_then(NodeTarget::id),
            },
            ExpandedItem::List(_) => ValueKind::List(&[]),
            ExpandedItem::StoredInstance(_) | ExpandedItem::WrittenInstance(_) | ExpandedItem::Geometry(_) | ExpandedItem::WrappedObject(_) => {
                ValueKind::Node { id: None }
            }
        }
    }
}

/// The shape of a value object.
pub(crate) fn value_kind(value: &Value<IriBuf>) -> ValueKind<'_, IriBuf, BlankIdBuf> {
    match value {
        Value::Literal(_, datatype) => ValueKind::Literal { datatype: datatype.as_ref() },
        Value::LangString(string) => ValueKind::LangString {
            language: string.language(),
            direction: string.direction(),
        },
        Value::Json(_) => ValueKind::Json,
    }
}

/// The shape of a value object of the NGSI-LD `DateTime` datatype.
pub(crate) fn date_time_kind() -> ValueKind<'static, IriBuf, BlankIdBuf> {
    ValueKind::Literal {
        datatype: Some(&reserved().date_time),
    }
}

/// The JSON a value object carries under `@value`, without its type,
/// language or direction: what a language map holds per language, and what
/// a value object compacting to its `@value` is written as.
pub(crate) fn scalar_of<'a>(value: &Value<IriBuf>) -> Compacted<'a> {
    // clone: the tree owns the scalar it holds, the item keeps its value
    // object
    match value {
        Value::Literal(literal, _) => match literal {
            Literal::Null => Compacted::Null,
            Literal::Boolean(flag) => Compacted::Boolean(*flag),
            Literal::Number(number) => Compacted::Number(number.clone()),
            Literal::String(text) => Compacted::String(Arc::from(text.as_str())),
        },
        Value::LangString(string) => Compacted::String(Arc::from(string.as_str())),
        Value::Json(json) => read_processor_json(json.clone(), &mut ProcessorCompacted), // clone: the expanded item keeps its literal
    }
}

/// The `DateTime` value object of `text`, as the processor reads it.
pub(crate) fn date_time_value(text: &str) -> Value<IriBuf> {
    Value::Literal(Literal::String(text.into()), Some(reserved().date_time.clone()))
}

/// The library's value object for a model literal.
fn literal_value(literal: &ModelLiteral, terms: &TermContext) -> Result<Value<IriBuf>, Undecidable> {
    let datatype = literal.datatype().map(|datatype| terms.datatype(datatype.as_str())).transpose()?;
    let scalar = match literal.value() {
        LiteralValue::Number(number) => Literal::Number(number_buf(number)?),
        LiteralValue::Boolean(flag) => Literal::Boolean(*flag),
        LiteralValue::String(text) => {
            let language = literal.language().map(|language| LenientLangTagBuf::from(language.as_str().to_owned()));
            let direction = literal.direction().map(direction);
            if language.is_some() || direction.is_some() {
                return LangString::new(text.as_str().into(), language, direction)
                    .map(Value::LangString)
                    .map_err(|_| Undecidable::UnrepresentableValue);
            }
            Literal::String(text.as_str().into())
        }
    };
    Ok(Value::Literal(scalar, datatype))
}

/// The library's `@json` value object for a JSON literal.
fn json_value(json: &JsonLiteral) -> Result<Value<IriBuf>, Undecidable> {
    json.to_processor_json().map(Value::Json).map_err(|_| Undecidable::UnrepresentableValue)
}

/// A number in the exact spelling the canonical codec writes it with.
fn number_buf(number: &JsonNumber) -> Result<NumberBuf, Undecidable> {
    serde_json::to_string(number)
        .map_err(|_| Undecidable::UnrepresentableValue)?
        .parse()
        .map_err(|_| Undecidable::UnrepresentableValue)
}

/// The library's base direction for a model one.
const fn direction(direction: LiteralDirection) -> Direction {
    match direction {
        LiteralDirection::Ltr => Direction::Ltr,
        LiteralDirection::Rtl => Direction::Rtl,
    }
}
