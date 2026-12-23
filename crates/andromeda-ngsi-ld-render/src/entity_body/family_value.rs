//! One attribute family's value member, and the previous member that shadows
//! it, in a reified representation.
//!
//! Every family names its value differently (clauses 4.5.2 to 4.5.24), and its
//! `showChanges` previous member has "the same representation" as that value
//! (clauses 4.5.21.2 and 4.5.22.2 say so of the lists, and the other families
//! read alike), so one writer serves both, whichever instance the previous
//! value is read from. A value member the instance holds as written, for the
//! JSON-LD processor to expand, is written as it was written.

use crate::{
    entity_body::{
        object_list_body::ObjectListBody,
        reified_member::Reification,
        value_body::{ValueBody, ValueListBody},
    },
    version::list_as_relationship::ListAsRelationship,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, coerced_term::CoercedTerm, uri::Uri};
use andromeda_ngsi_ld_model::attribute::{
    geo_property_value::GeoPropertyValue,
    instance::Attribute,
    language_property::{LanguageMap, LanguageMapValue},
    one_or_many::OneOrMany,
    value_member::ValueMember,
};
use serde::{Serialize, Serializer, ser::Error as _};
use thiserror::Error;

/// One family's value, written as its value member or its previous member.
#[derive(Debug, Clone, Copy)]
pub(crate) enum FamilyValue<'a> {
    /// A Property's value.
    Value(ValueBody<'a>),
    /// A Relationship's target or targets, as written (clause 4.5.3.2).
    Targets(&'a OneOrMany<Uri>),
    /// A `VocabProperty`'s vocabulary terms.
    Vocab(&'a OneOrMany<CoercedTerm>),
    /// A `GeoProperty`'s geometry.
    Geometry(&'a GeoPropertyValue),
    /// A `LanguageProperty`'s language map.
    LanguageMap(&'a LanguageMap),
    /// The text a `lang` filter converts a `LanguageProperty`'s map to, the
    /// value of the Property clause 4.15 answers.
    Text(&'a LanguageMapValue),
    /// A `JsonProperty`'s JSON value.
    Json(&'a JsonLiteral),
    /// A `ListProperty`'s values.
    ValueList(ValueListBody<'a>),
    /// A `ListRelationship`'s targets.
    ObjectList(ObjectListBody<'a>),
    /// A `ListRelationship`'s targets, written as the `object` of the
    /// Relationship Table 4.3.6.8-1 reformats it as.
    ListAsRelationship(ListAsRelationship<'a>),
    /// A value member the instance holds as written for the JSON-LD
    /// processor; `None` when the instance holds no such member.
    Held(Option<&'a JsonLiteral>),
}

/// A value member held as written that the instance does not hold.
#[derive(Debug, Error)]
#[error("the instance holds no value member as written, though its value member says it does")]
struct HeldValueMissing;

impl<'a> FamilyValue<'a> {
    /// The value member `attribute` carries.
    pub(crate) fn current(attribute: &'a Attribute, reification: Reification) -> FamilyValue<'a> {
        let held = || FamilyValue::Held(attribute.held_value());
        match attribute {
            Attribute::Property(property) => read_or(&property.value, held, |value| FamilyValue::Value(ValueBody(value))),
            Attribute::Relationship(relationship) => read_or(&relationship.object, held, FamilyValue::Targets),
            Attribute::VocabProperty(vocab_property) => read_or(&vocab_property.vocab, held, FamilyValue::Vocab),
            Attribute::GeoProperty(geo_property) => read_or(&geo_property.value, held, FamilyValue::Geometry),
            Attribute::LanguageProperty(language_property) => read_or(&language_property.language_map, held, FamilyValue::LanguageMap),
            Attribute::JsonProperty(json_property) => read_or(&json_property.json, held, FamilyValue::Json),
            Attribute::ListProperty(list_property) => read_or(&list_property.value_list, held, |values| FamilyValue::ValueList(ValueListBody(values))),
            Attribute::ListRelationship(list_relationship) => read_or(&list_relationship.object_list, held, |list| {
                FamilyValue::ObjectList(ObjectListBody::new(list, reification))
            }),
        }
    }

    /// The value, as the member of `family` writes it once Table 4.3.6.8-1
    /// reformats the family that carries it: a `ListRelationship`'s list
    /// becomes the `object` of a Relationship, and every other value
    /// moves under its generalization's key unchanged.
    pub(crate) fn written_as(self, family: AttributeType) -> FamilyValue<'a> {
        match self {
            FamilyValue::ObjectList(list) if family == AttributeType::Relationship => FamilyValue::ListAsRelationship(list.as_relationship()),
            unchanged @ (FamilyValue::Value(_)
            | FamilyValue::Targets(_)
            | FamilyValue::Vocab(_)
            | FamilyValue::Geometry(_)
            | FamilyValue::LanguageMap(_)
            | FamilyValue::Text(_)
            | FamilyValue::Json(_)
            | FamilyValue::ValueList(_)
            | FamilyValue::ObjectList(_)
            | FamilyValue::ListAsRelationship(_)
            | FamilyValue::Held(_)) => unchanged,
        }
    }

    /// The previous member `attribute` itself carries, if any.
    pub(crate) fn previous(attribute: &'a Attribute, reification: Reification) -> Option<FamilyValue<'a>> {
        match attribute {
            Attribute::Property(property) => property.previous_value.as_ref().map(|previous| FamilyValue::Value(ValueBody(previous))),
            Attribute::Relationship(relationship) => relationship.previous_object.as_ref().map(FamilyValue::Targets),
            Attribute::VocabProperty(vocab_property) => vocab_property.previous_vocab.as_ref().map(FamilyValue::Vocab),
            Attribute::GeoProperty(geo_property) => geo_property.previous_value.as_ref().map(FamilyValue::Geometry),
            Attribute::LanguageProperty(language_property) => language_property.previous_language_map.as_ref().map(FamilyValue::LanguageMap),
            Attribute::JsonProperty(json_property) => json_property.previous_json.as_ref().map(FamilyValue::Json),
            Attribute::ListProperty(list_property) => list_property
                .previous_value_list
                .as_deref()
                .map(|previous| FamilyValue::ValueList(ValueListBody(previous))),
            Attribute::ListRelationship(list_relationship) => list_relationship
                .previous_object_list
                .as_ref()
                .map(|previous| FamilyValue::ObjectList(ObjectListBody::new(previous, reification))),
        }
    }
}

impl Serialize for FamilyValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            FamilyValue::Value(value) => value.serialize(serializer),
            FamilyValue::Targets(targets) => targets.serialize(serializer),
            FamilyValue::Vocab(vocab) => vocab.serialize(serializer),
            FamilyValue::Geometry(geometry) => geometry.serialize(serializer),
            FamilyValue::LanguageMap(language_map) => language_map.serialize(serializer),
            FamilyValue::Text(text) => text.serialize(serializer),
            FamilyValue::Json(json) => json.serialize(serializer),
            FamilyValue::ValueList(values) => values.serialize(serializer),
            FamilyValue::ObjectList(list) => list.serialize(serializer),
            FamilyValue::ListAsRelationship(object) => object.serialize(serializer),
            FamilyValue::Held(held) => held.ok_or_else(|| S::Error::custom(HeldValueMissing))?.serialize(serializer),
        }
    }
}

/// The family value `read` makes of a decoded value member, or `held` for one
/// the instance holds as written.
fn read_or<'a, T>(member: &'a ValueMember<T>, held: impl FnOnce() -> FamilyValue<'a>, read: impl FnOnce(&'a T) -> FamilyValue<'a>) -> FamilyValue<'a> {
    member.read().map_or_else(held, read)
}
