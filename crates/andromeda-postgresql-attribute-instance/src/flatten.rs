//! Flattening one attribute instance into its stored members, and its
//! sub-attribute tree into `sub_attribute` elements.
//!
//! A sub-attribute tree becomes elements in pre-order: every element before its
//! children, siblings and the dataset instances of one sub-attribute in written
//! order, each naming its parent by array position (0 for the instance that
//! holds the tree).
//!
//! A value lands in the typed column or field its shape names: one scalar in
//! its own column, everything else in `value_object` as the structured value
//! codec writes it for history. A value declared as a clause 4.6.3 time value
//! is held by its kind: a `DateTime` as its instant, a `Date` as its text, a
//! `Time` in its fixed-width storage encoding. A JSON string declared as an
//! XSD number is held as the number it names, one declared as `xsd:boolean`
//! as the Boolean. A string declared as none of them is a String, held as
//! written. The instance must be one a write commits (its
//! values in their committed spelling), since storage keeps nothing else.
//!
//! Each element is handed back beside the structured value its `value_object`
//! was written from, so what is derived from the value, the equality keys of
//! the tree, reads the typed value and never the text it was written as.

use crate::{
    name_keys::NameKeys,
    stored_json::StoredJson,
    stored_members::InstanceMembers,
    stored_proof::StoredProof,
    stored_value::{LiteralAnnotation, StoredValue},
    sub_attribute::SubAttributeElement,
    sub_attribute_keys::SubAttributeKeyError,
};
use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_entity::{
    attributes::Attributes,
    expanded_value::{ExpandedValue, ValueNode},
    family_value::FamilyValue,
    geo_value::GeoValue,
    instance::Instance,
    list_object::ListObject,
    literal::{Literal, LiteralValue},
    proof::attribute_proof::AttributeProof,
};
use andromeda_ngsi_ld_lexicon::{
    attribute_name::AttributeName,
    datatype::{declaration::LiteralDeclaration, declared_value::DeclaredValue},
    identifier::Identifier,
    reference::NgsiLdReference,
    time::{date_time::NgsiLdDateTime, system_instant::SystemInstant, value::TimeValue},
};
use andromeda_ngsi_ld_model::temporal::structured_value::StructuredValue;
use andromeda_ngsi_ld_number::json_value::json_error_text::JsonErrorText;
use andromeda_postgresql_stored_values::{attribute_kind_code::stored_attribute_kind, entity_type_name_key::EntityTypeNameKey};
use serde::Serialize;
use thiserror::Error;

/// An Entity's attributes that cannot be written as rows.
#[derive(Debug, Error)]
pub enum FlattenError {
    /// An attribute name has no dictionary key.
    #[error("the attribute '{0}' has no dictionary key")]
    UnresolvedAttribute(AttributeName),
    /// A datatype, `valueType` or `objectType` IRI has no dictionary key.
    #[error("the type '{0}' has no dictionary key")]
    UnresolvedType(NgsiLdReference),
    /// A top-level instance carries no system times; a write stamps every one
    /// (clause 4.8) before it commits.
    #[error("an instance of '{0}' carries no system times")]
    Unstamped(AttributeName),
    /// A value is not one a write commits: a declared value not in its served
    /// spelling, or no value of its declared datatype, or a list item target
    /// not wrapped. Storage would read back another state than the one flattened.
    #[error("an instance of '{0}' holds a value a write does not commit")]
    UncommittedValue(AttributeName),
    /// A `JsonProperty` holds several JSON literals, which the structured value
    /// codec stores one of.
    #[error("an instance of '{0}' holds several JSON literals")]
    SeveralJsonLiterals(AttributeName),
    /// An Entity holds more attribute instances than a row ordinal counts, or
    /// an instance more sub-attribute instances than an element position does.
    #[error("an instance of '{0}' holds more instances than storage numbers")]
    TooManyInstances(AttributeName),
    /// A structured value, geometry members or a proof's further members
    /// could not be written as JSON, which the model never produces.
    #[error("a stored JSON piece could not be written: {}", JsonErrorText::new(.0))]
    Json(#[from] sonic_rs::Error),
    /// The equality keys of a sub-attribute tree cannot be computed.
    #[error(transparent)]
    SubAttributeKeys(#[from] SubAttributeKeyError),
}

/// One element a flattening wrote, beside what it was written from.
#[derive(Clone, Copy, Debug)]
pub struct WrittenElement<'a> {
    /// The element.
    pub element: &'a SubAttributeElement,
    /// The structured value its `value_object` was written from; `None` when
    /// its value sits in a typed column or field.
    pub structured: Option<&'a StructuredValue>,
    /// The `valueType` of the instance it was flattened from.
    pub value_type: Option<&'a NgsiLdReference>,
}

/// A value as flattening stores it, beside the structured value its
/// `value_object` was written from.
type FlattenedValue = (StoredValue, Option<StructuredValue>);

/// Append the instances of `attributes`, sub-attributes of the element at
/// `parent`, and their descendants to `elements` in pre-order, handing each to
/// `written` beside what it was written from before it is appended.
///
/// # Errors
///
/// Returns [`FlattenError`] when a name has no key in `keys`, when an
/// instance is not one a write commits, or when `written` refuses an element.
pub fn push_elements(
    attributes: &Attributes,
    parent: i32,
    keys: &NameKeys,
    elements: &mut Vec<SubAttributeElement>,
    written: &mut impl FnMut(WrittenElement<'_>) -> Result<(), FlattenError>,
) -> Result<(), FlattenError> {
    for (name, instances) in attributes.iter() {
        for (dataset_id, instance) in instances.iter() {
            let (members, structured) = flattened_members(name, dataset_id, instance, keys)?;
            let element = SubAttributeElement {
                parent,
                members,
                created_at: instance.created_at().map(SystemInstant::get),
                modified_at: instance.modified_at().map(SystemInstant::get),
            };
            written(WrittenElement {
                element: &element,
                structured: structured.as_ref(),
                value_type: instance.value().value_type(),
            })?;
            elements.push(element);
            // clone: the error outlives the borrowed attribute name it reports.
            let position = i32::try_from(elements.len()).map_err(|_| FlattenError::TooManyInstances(name.clone()))?;
            push_elements(instance.sub_attributes(), position, keys, elements, written)?;
        }
    }
    Ok(())
}

/// The members of one instance of `name`.
///
/// # Errors
///
/// Returns [`FlattenError`] when a name has no key in `keys`, or when the
/// instance is not one a write commits.
pub fn members(name: &AttributeName, dataset_id: Option<&Identifier>, instance: &Instance, keys: &NameKeys) -> Result<InstanceMembers, FlattenError> {
    flattened_members(name, dataset_id, instance, keys).map(|(members, _)| members)
}

/// The members of one instance of `name`, beside the structured value its
/// `value_object` is written from.
fn flattened_members(
    name: &AttributeName,
    dataset_id: Option<&Identifier>,
    instance: &Instance,
    keys: &NameKeys,
) -> Result<(InstanceMembers, Option<StructuredValue>), FlattenError> {
    let family = instance.value();
    // clone: the error outlives the borrowed type reference it reports.
    let type_key = |reference: &NgsiLdReference| keys.type_name(reference).ok_or_else(|| FlattenError::UnresolvedType(reference.clone()));
    let (value, structured) = stored_value(name, family, keys)?;
    let members = InstanceMembers {
        // clone: the error outlives the borrowed attribute name it reports.
        attribute_name_key: keys.attribute(name).ok_or_else(|| FlattenError::UnresolvedAttribute(name.clone()))?,
        dataset_id: dataset_id.cloned(),
        attribute_kind: stored_attribute_kind(instance.family()),
        value,
        value_type_key: family.value_type().map(type_key).transpose()?,
        object_type_keys: family.object_types().iter().map(type_key).collect::<Result<_, _>>()?,
        unit_code: family.unit_code(),
        observed_at: instance.observed_at().map(NgsiLdDateTime::get),
        expires_at: instance.expires_at().map(NgsiLdDateTime::get),
    };
    Ok((members, structured))
}

/// The value of one instance of `name`, in the column its shape names,
/// beside the structured value `value_object` is written from.
fn stored_value(name: &AttributeName, family: &FamilyValue, keys: &NameKeys) -> Result<FlattenedValue, FlattenError> {
    match family {
        FamilyValue::Property { values, value_type, .. } => match scalar_literal(values) {
            Some(literal) => literal_value(name, literal, value_type.as_ref(), keys).map(column),
            None => object(StructuredValue::Values(values.iter().map(ExpandedValue::to_fragment).collect())),
        },
        FamilyValue::Proof(proof) => sealed(proof, keys).map(column),
        FamilyValue::GeoProperty { geometry, .. } => Ok(column(match geometry {
            GeoValue::Geometry(geometry) => StoredValue::Geometry {
                form: geometry.form().clone(),
                members: geometry.members().map(stored_json).transpose()?,
            },
            GeoValue::Encoded(encoded) => StoredValue::String {
                text: encoded.as_str().to_owned(),
                annotation: LiteralAnnotation::Plain,
            },
        })),
        FamilyValue::Relationship { objects, .. } => match objects.as_slice() {
            [object] => Ok(column(StoredValue::Uri(object.clone()))),
            _ => object(StructuredValue::Objects(objects.clone())),
        },
        FamilyValue::LanguageProperty { entries, .. } => object(StructuredValue::LanguageMap(entries.to_fragment())),
        FamilyValue::VocabProperty { vocab, .. } => match vocab.as_slice() {
            [term] => Ok(column(StoredValue::String {
                text: term.as_str().to_owned(),
                annotation: LiteralAnnotation::Plain,
            })),
            _ => object(StructuredValue::Vocabs(vocab.clone())),
        },
        FamilyValue::JsonProperty { json, .. } => match json.as_slice() {
            [literal] => object(StructuredValue::Json(literal.clone())),
            _ => Err(FlattenError::SeveralJsonLiterals(name.clone())),
        },
        FamilyValue::ListProperty { items, .. } => object(StructuredValue::List(items.iter().map(ExpandedValue::to_fragment).collect())),
        FamilyValue::ListRelationship { objects, .. } => objects
            .iter()
            .map(|object| match object {
                ListObject::Wrapped(uri) => Ok(uri.clone()),
                // clone: the error outlives the borrowed attribute name it reports.
                ListObject::Bare(_) | ListObject::Literal(_) => Err(FlattenError::UncommittedValue(name.clone())),
            })
            .collect::<Result<Vec<_>, _>>()
            .and_then(|targets| object(StructuredValue::ObjectList(targets))),
    }
}

/// The stored value of a data-integrity seal: its seals and the members of its
/// proof in fields of their own, the proof's `@id` and further members as the
/// structured value codec writes a node of them.
fn sealed(proof: &AttributeProof, keys: &NameKeys) -> Result<StoredValue, FlattenError> {
    let seals = proof.seals();
    let integrity = proof.proof();
    let entity_type_keys = seals
        .entity_types()
        .as_slice()
        .iter()
        .map(|entity_type| {
            keys.entity_type(entity_type)
                .ok_or_else(|| FlattenError::UnresolvedType(NgsiLdReference::from(entity_type)))
        })
        .collect::<Result<_, _>>()?;
    let members = if integrity.id().is_none() && integrity.further().is_empty() {
        None
    } else {
        // clone: the stored node is built beside the proof, which stays held.
        let node = ValueNode::new(integrity.id().cloned(), Vec::new(), integrity.further().clone());
        Some(StoredJson::new(
            StructuredValue::Values(vec![ExpandedValue::Node(Box::new(node)).to_fragment()]).to_stored_json()?,
        ))
    };
    Ok(StoredValue::Proof(Box::new(StoredProof {
        entity_id: seals.entity_id().clone(), // clone: the stored seal owns its copy of the held one.
        entity_type_keys,
        created: integrity.created(),
        verification_method: integrity.verification_method().clone(), // clone: the stored seal owns its copy of the held one.
        cryptosuite: integrity.cryptosuite().clone(),                 // clone: the stored seal owns its copy of the held one.
        proof_purpose: integrity.proof_purpose().clone(),             // clone: the stored seal owns its copy of the held one.
        proof_value: integrity.proof_value().clone(),                 // clone: the stored seal owns its copy of the held one.
        members,
    })))
}

/// The literal a Property's values hold as one scalar: a single literal with
/// no direction. Any other value is held whole in `value_object`.
#[must_use]
pub fn scalar_literal(values: &[ExpandedValue]) -> Option<&Literal> {
    match values {
        [ExpandedValue::Literal(literal)] if literal.direction().is_none() => Some(literal),
        [ExpandedValue::Literal(_) | ExpandedValue::Json(_) | ExpandedValue::Node(_) | ExpandedValue::List(_)] | [] | [_, _, ..] => None,
    }
}

/// The value of a Property holding one literal with no direction, beside the
/// `valueType` `value_type`.
fn literal_value(name: &AttributeName, literal: &Literal, value_type: Option<&NgsiLdReference>, keys: &NameKeys) -> Result<StoredValue, FlattenError> {
    let datatype = literal
        .datatype()
        // clone: the error outlives the borrowed datatype it reports.
        .map(|datatype| keys.type_name(datatype).ok_or_else(|| FlattenError::UnresolvedType(datatype.clone())))
        .transpose()?;
    let text = match literal.value() {
        LiteralValue::Number(number) => {
            return Ok(StoredValue::Number {
                number: number.clone(),
                datatype,
            });
        }
        LiteralValue::Boolean(flag) => return Ok(StoredValue::Boolean { flag: *flag, datatype }),
        LiteralValue::String(text) => text,
    };
    let declared = match DeclaredValue::of(LiteralDeclaration::new(literal.datatype(), value_type), literal.value().primitive()) {
        None => {
            return Ok(StoredValue::String {
                text: text.to_string(),
                annotation: string_annotation(literal, datatype),
            });
        }
        Some(Ok(value)) if value.to_string() == text.as_str() => value,
        // clone: the error outlives the borrowed attribute name it reports.
        Some(Ok(_) | Err(_)) => return Err(FlattenError::UncommittedValue(name.clone())),
    };
    Ok(match declared {
        DeclaredValue::Time(TimeValue::DateTime(instant)) => StoredValue::DateTime {
            instant: instant.get(),
            datatype,
        },
        DeclaredValue::Time(TimeValue::Date(date)) => StoredValue::Date { date, datatype },
        DeclaredValue::Time(TimeValue::Time(time)) => StoredValue::Time { time, datatype },
        DeclaredValue::Number { number, .. } => StoredValue::DeclaredNumber { number, datatype },
        DeclaredValue::Boolean(flag) => StoredValue::DeclaredBoolean { flag, datatype },
    })
}

/// What a string literal carries beside its text.
fn string_annotation(literal: &Literal, datatype: Option<EntityTypeNameKey>) -> LiteralAnnotation {
    match (datatype, literal.language()) {
        (Some(datatype), _) => LiteralAnnotation::Datatype(datatype),
        (None, Some(language)) => LiteralAnnotation::Language(language.clone()),
        (None, None) => LiteralAnnotation::Plain,
    }
}

/// A value in its typed column or field, written from no structured value.
const fn column(value: StoredValue) -> FlattenedValue {
    (value, None)
}

/// A structured value in `value_object`, beside the value it is written from.
fn object(value: StructuredValue) -> Result<FlattenedValue, FlattenError> {
    Ok((StoredValue::Object(StoredJson::new(value.to_stored_json()?)), Some(value)))
}

/// A piece in the JSON its codec writes.
fn stored_json(piece: &impl Serialize) -> Result<StoredJson, FlattenError> {
    Ok(StoredJson::new(RawJson::of(piece)?))
}
