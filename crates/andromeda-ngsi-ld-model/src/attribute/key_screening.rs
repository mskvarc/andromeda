//! The clause 4.6.4 key rule, read off the typed compact attribute members.
//!
//! Clause 4.6.4 forbids a key, or a JSON `null`, JSON-LD expansion would drop
//! or rewrite past recovery. Clause 5.5.7's `@context` below the top level is
//! not among them: it is part of the request's user `@context`, refused by the
//! user `@context` admission before this screening runs. The attribute types
//! of clause 5.2.4 and the seals of clause 4.5.2.2 are not among them either:
//! the decode of the request refuses a node either rule refuses, so a decoded
//! payload holds none. The rule is applied to what the decode holds, member by
//! member, rather than to a JSON copy of the whole entity rendered back for
//! it:
//!
//! - every client-written JSON value inside a typed instance is read by the
//!   representation crate's own walk, through the terms of the request's
//!   context, its location reported from the top of the entity;
//! - a typed instance is keyed by its family's members and by attribute names,
//!   so it can carry a refused key only in the name of a sub-attribute, inside
//!   a JSON value, inside a member held as written under a term that redefines
//!   its core term, or inside a sub-attribute, and only those are read;
//! - a typed geometry is RFC 7946 positions and the foreign members written
//!   beside them, and only the foreign members are read, which is what keeps a
//!   large geometry out of the screening.
//!
//! The rule reports the first fault in the member order of the compact JSON it
//! is stated over.

use crate::{
    attribute::{
        geo_property_value::GeoPropertyValue,
        inline_entity::InlineEntity,
        instance::{Attribute, AttributeValue},
        merge_instance::MergeInstance,
        merge_member::MergeMember,
        merge_value::MergeValue,
        one_or_many::OneOrMany,
        patched::Patched,
        value::NgsiLdValue,
    },
    entity::Entity,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_geometry::{foreign_members::ForeignMembers, geojson_members::GeoJsonMembers};
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, JsonPointerSegment};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::{NameStanding, compact_key_error::CompactKeyError, screen_keys_in_nested_value, screen_keys_under_term, screen_member_name},
    embedded_context_admission::is_native_json_member,
    expansion_key_terms::ExpansionKeyTerms,
    redefined_members::{RedefinedMember, RedefinedMembers},
};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// One member name as a pointer segment.
#[must_use]
pub fn member_segment(name: &str) -> JsonPointerSegment {
    JsonPointerSegment::Member(Box::from(name))
}

/// `prefix` followed by one more segment.
fn extended(prefix: &[JsonPointerSegment], next: JsonPointerSegment) -> Vec<JsonPointerSegment> {
    prefix.iter().cloned().chain([next]).collect()
}

/// The key rule over one attribute member standing at `at`, its keys read
/// through `terms`; the NGSI-LD Null carries no key.
///
/// # Errors
///
/// Returns the first key or null clause 4.6.4 refuses.
pub fn screen_keys_in_member(member: &AttributeValue, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    match member {
        AttributeValue::Single(instance) => screen_keys_in_instance(instance, at, terms),
        AttributeValue::Multiple(instances) => screen_keys_in_instances(instances, at, terms),
        AttributeValue::NgsiLdNull => Ok(()),
    }
}

/// The key rule over the instances of one attribute standing at `at`, each
/// instance in order.
///
/// # Errors
///
/// Returns the first key or null clause 4.6.4 refuses.
pub fn screen_keys_in_instances(instances: &[Attribute], at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    instances
        .iter()
        .enumerate()
        .try_for_each(|(index, instance)| screen_keys_in_instance(instance, &extended(at, JsonPointerSegment::Index(index)), terms))
}

/// The key rule over the members of one compact node an entity or an
/// instance holds as written, the node standing at `at`: each value read as
/// the term it was written under reads it, so not at all under a term typed
/// `@json`, and located at the core member it stands for, as a member written
/// under a faithful alias is.
///
/// # Errors
///
/// Returns the first key or null clause 4.6.4 refuses.
pub fn screen_keys_in_redefined(redefined: &RedefinedMembers, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    redefined
        .iter()
        .try_for_each(|member| screen_keys_in_held(member, &extended(at, member_segment(member.core())), terms))
}

/// The key rule over one typed instance standing at `at`: its client-written
/// JSON values, its members held as written and its sub-attributes, in member
/// order. Its own keys are the typed members of its family and attribute
/// names; a `@context` among them is the user `@context` admission's to refuse,
/// before this is reached.
fn screen_keys_in_instance(instance: &Attribute, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let common = instance.common();
    let mut slots: Vec<(&str, WrittenSlot<'_>)> = written_values(instance);
    slots.extend(common.redefined.iter().map(|member| (member.core(), WrittenSlot::Redefined(member))));
    slots.extend(
        common
            .sub_attributes
            .iter()
            .filter(|(name, _)| !is_native_json_member(name.as_str()))
            .map(|(name, value)| (name.as_str(), WrittenSlot::SubAttribute(value))),
    );
    slots.sort_unstable_by_key(|(name, _)| *name);
    slots.into_iter().try_for_each(|(name, slot)| {
        let at = extended(at, member_segment(name));
        match slot {
            WrittenSlot::Value(value) => screen_keys_in_value(value, &at, terms),
            WrittenSlot::Values(values) => values
                .iter()
                .enumerate()
                .try_for_each(|(index, value)| screen_keys_in_value(value, &extended(&at, JsonPointerSegment::Index(index)), terms)),
            WrittenSlot::Literal(literal) => screen_keys_in_written(literal, &at, terms),
            WrittenSlot::Geometry(geometry) => screen_keys_in_geometry(geometry, &at, terms),
            WrittenSlot::Linked(OneOrMany::One(entity)) => screen_keys_in_entity(entity, &at, terms),
            WrittenSlot::Linked(OneOrMany::Many(entities)) => entities
                .iter()
                .enumerate()
                .try_for_each(|(index, entity)| screen_keys_in_entity(entity, &extended(&at, JsonPointerSegment::Index(index)), terms)),
            WrittenSlot::Redefined(member) => screen_keys_in_held(member, &at, terms),
            WrittenSlot::SubAttribute(member) => {
                screen_name(name, &at, terms)?;
                screen_keys_in_member(member, &at, terms)
            }
        }
    })
}

/// A member of a typed instance that can carry a key or a null the rule
/// refuses.
enum WrittenSlot<'a> {
    /// One client-written value.
    Value(&'a NgsiLdValue),
    /// An ordered list of client-written values.
    Values(&'a [NgsiLdValue]),
    /// A client-written JSON value the family holds as written.
    Literal(&'a JsonLiteral),
    /// A `GeoProperty` value, whose foreign members are client-written.
    Geometry(&'a GeoPropertyValue),
    /// Inline Linked Entities a client wrote.
    Linked(&'a InlineEntity),
    /// A member held as written under the term it was written with.
    Redefined(&'a RedefinedMember),
    /// A sub-attribute.
    SubAttribute(&'a AttributeValue),
}

/// The members of `instance`'s own family that hold client-written JSON.
fn written_values(instance: &Attribute) -> Vec<(&'static str, WrittenSlot<'_>)> {
    match instance {
        Attribute::Property(property) => [
            property.value.read().map(|value| (compact_properties::VALUE, WrittenSlot::Value(value))),
            property
                .previous_value
                .as_ref()
                .map(|previous| (compact_properties::PREVIOUS_VALUE, WrittenSlot::Value(previous))),
            property
                .entity_id_sealed
                .as_ref()
                .map(|seal| (compact_properties::ENTITY_ID_SEALED, WrittenSlot::Literal(seal))),
            property
                .entity_type_sealed
                .as_ref()
                .map(|seal| (compact_properties::ENTITY_TYPE_SEALED, WrittenSlot::Literal(seal))),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Attribute::GeoProperty(geo_property) => [
            geo_property.value.read().map(|value| (compact_properties::VALUE, WrittenSlot::Geometry(value))),
            geo_property
                .previous_value
                .as_ref()
                .map(|previous| (compact_properties::PREVIOUS_VALUE, WrittenSlot::Geometry(previous))),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Attribute::ListProperty(list_property) => [list_property
            .value_list
            .read()
            .map(|values| (compact_properties::VALUE_LIST, WrittenSlot::Values(values)))]
        .into_iter()
        .chain([list_property
            .previous_value_list
            .as_deref()
            .map(|previous| (compact_properties::PREVIOUS_VALUE_LIST, WrittenSlot::Values(previous)))])
        .flatten()
        .collect(),
        Attribute::Relationship(relationship) => relationship
            .entity
            .iter()
            .map(|entities| (compact_properties::ENTITY, WrittenSlot::Linked(entities)))
            .collect(),
        Attribute::ListRelationship(list_relationship) => list_relationship
            .entity_list
            .iter()
            .map(|entities| (compact_properties::ENTITY_LIST, WrittenSlot::Linked(entities)))
            .collect(),
        Attribute::VocabProperty(_) | Attribute::LanguageProperty(_) | Attribute::JsonProperty(_) => Vec::new(),
    }
}

/// The key rule over one merge member standing at `at`; the NGSI-LD Null
/// carries no key.
///
/// # Errors
///
/// Returns the first key or null clause 4.6.4 refuses.
pub fn screen_keys_in_merge_member(member: &MergeMember, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    match member {
        MergeMember::Single(instance) => screen_keys_in_merge_instance(instance, at, terms),
        MergeMember::Multiple(instances) => instances
            .iter()
            .enumerate()
            .try_for_each(|(index, instance)| screen_keys_in_merge_instance(instance, &extended(at, JsonPointerSegment::Index(index)), terms)),
        MergeMember::NgsiLdNull => Ok(()),
    }
}

/// The key rule over one merge instance standing at `at`: the value it
/// writes, its seals, its members held as written and its sub-attributes, in
/// member order.
fn screen_keys_in_merge_instance(instance: &MergeInstance, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let mut slots: Vec<(&str, MergeSlot<'_>)> = [
        match &instance.value {
            Some(Patched::Set(value)) => Some((value.family().compact_value_key(), MergeSlot::Value(value))),
            Some(Patched::Null) | None => None,
        },
        instance
            .entity_id_sealed
            .as_ref()
            .map(|seal| (compact_properties::ENTITY_ID_SEALED, MergeSlot::Literal(seal))),
        instance
            .entity_type_sealed
            .as_ref()
            .map(|seal| (compact_properties::ENTITY_TYPE_SEALED, MergeSlot::Literal(seal))),
    ]
    .into_iter()
    .flatten()
    .collect();
    slots.extend(instance.redefined.iter().map(|member| (member.core(), MergeSlot::Redefined(member))));
    slots.extend(
        instance
            .sub_attributes
            .iter()
            .filter(|(name, _)| !is_native_json_member(name.as_str()))
            .map(|(name, member)| (name.as_str(), MergeSlot::SubAttribute(member))),
    );
    slots.sort_unstable_by_key(|(name, _)| *name);
    slots.into_iter().try_for_each(|(name, slot)| {
        let at = extended(at, member_segment(name));
        match slot {
            MergeSlot::Value(value) => screen_keys_in_merge_value(value, &at, terms),
            MergeSlot::Literal(literal) => screen_keys_in_written(literal, &at, terms),
            MergeSlot::Redefined(member) => screen_keys_in_held(member, &at, terms),
            MergeSlot::SubAttribute(member) => {
                screen_name(name, &at, terms)?;
                screen_keys_in_merge_member(member, &at, terms)
            }
        }
    })
}

/// A member of a merge instance that can carry a key or a null the rule
/// refuses.
enum MergeSlot<'a> {
    /// The value the instance writes.
    Value(&'a MergeValue),
    /// A client-written JSON value held as written.
    Literal(&'a JsonLiteral),
    /// A member held as written under the term it was written with.
    Redefined(&'a RedefinedMember),
    /// A sub-attribute.
    SubAttribute(&'a MergeMember),
}

/// The key rule over the value a merge instance writes. A JSON literal of a
/// `JsonProperty` is data the processor never expands, a language map is
/// keyed by tags, and the identifiers of the relationship and vocabulary
/// families are strings, so only a Property's values and a geometry's foreign
/// members carry keys.
fn screen_keys_in_merge_value(value: &MergeValue, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    match value {
        MergeValue::Property(value) => screen_keys_in_value(value, at, terms),
        MergeValue::ListProperty(values) => values
            .iter()
            .enumerate()
            .try_for_each(|(index, value)| screen_keys_in_value(value, &extended(at, JsonPointerSegment::Index(index)), terms)),
        MergeValue::GeoProperty(geometry) => screen_keys_in_geometry(geometry, at, terms),
        MergeValue::Relationship(_)
        | MergeValue::VocabProperty(_)
        | MergeValue::LanguageProperty(_)
        | MergeValue::JsonProperty(_)
        | MergeValue::ListRelationship(_) => Ok(()),
    }
}

/// The key rule over one inline Linked Entity standing at `at`: the names of
/// its attributes, its attribute members and its members held as written, in
/// member order.
fn screen_keys_in_entity(entity: &Entity, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let mut members: Vec<_> = entity.attribute_members().filter(|(name, _)| !is_native_json_member(name)).collect();
    members.sort_unstable_by_key(|(name, _)| *name);
    members.into_iter().try_for_each(|(name, member)| {
        let at = extended(at, member_segment(name));
        screen_name(name, &at, terms)?;
        screen_keys_in_member(member, &at, terms)
    })?;
    screen_keys_in_redefined(&entity.redefined, at, terms)
}

/// The key rule over the foreign members of a geometry standing at `at`: each
/// name, and each value read under the term its name is. A geometry written
/// as a string (clause 4.7.2) is no JSON-LD.
fn screen_keys_in_geometry(geometry: &GeoPropertyValue, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let foreign = match geometry {
        GeoPropertyValue::Geometry(geometry) => geometry.members().map(GeoJsonMembers::foreign),
        GeoPropertyValue::Encoded(_) | GeoPropertyValue::Null(_) | GeoPropertyValue::Oversized(_) => None,
    };
    foreign.into_iter().flat_map(ForeignMembers::iter).try_for_each(|(name, value)| {
        let at = extended(at, member_segment(name.as_ref()));
        screen_name(name.as_ref(), &at, terms)?;
        screen_keys_under(name.as_ref(), value, &at, terms)
    })
}

/// The name rule over a member standing below the top level at `at`, its
/// name last.
fn screen_name(name: &str, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    let parent = at.split_last().map_or(at, |(_, parent)| parent);
    screen_member_name(name, NameStanding::Attribute, terms).map_err(|error| error.relocated(|path| located(parent, path)))
}

/// The key rule over one client-written value.
fn screen_keys_in_value(value: &NgsiLdValue, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    screen_keys_in_written(value.literal(), at, terms)
}

/// The key rule over one value carried as written, standing at `at` below the
/// top level, read by the representation crate's own walk and located from
/// the top of the entity.
fn screen_keys_in_written(value: &JsonLiteral, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    screen_keys_in_nested_value(value.piece(), terms).map_err(|error| error.relocated(|path| located(at, path)))
}

/// The key rule over the value of the member `name` standing at `at`, read
/// under the term `name` is.
fn screen_keys_under(name: &str, value: &JsonLiteral, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    screen_keys_under_term(name, value.piece(), terms).map_err(|error| error.relocated(|path| located(at, path)))
}

/// The key rule over a member held as written, standing at `at`, read under
/// the term it was written with.
fn screen_keys_in_held(member: &RedefinedMember, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    screen_keys_under(member.key(), member.value(), at, terms)
}

/// A pointer the representation crate's walk reported from the value it was
/// handed, located instead from `at`.
fn located(at: &[JsonPointerSegment], found: &JsonPointer) -> JsonPointer {
    JsonPointer::from_segments(at.iter().chain(found.segments()).cloned().collect())
}
