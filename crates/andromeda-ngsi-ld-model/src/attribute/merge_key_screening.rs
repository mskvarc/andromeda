//! The clause 4.6.4 key rule, read off the typed members of a merge fragment
//! (clause 5.5.12).
//!
//! A merge instance writes its family's value, its seals, members held as
//! written and sub-attributes, each screened as the same member of an
//! attribute instance is; the NGSI-LD Null a merge writes to remove a member
//! carries no key.

use crate::attribute::{
    key_screening::{
        extended,
        member_segment,
        screen_keys_in_geometry,
        screen_keys_in_held,
        screen_keys_in_value,
        screen_keys_in_written,
        screen_language_map,
        screen_name,
    },
    merge_instance::MergeInstance,
    merge_member::MergeMember,
    merge_value::{LanguageMapPatch, MergeValue},
    patched::Patched,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, JsonPointerSegment};
use andromeda_ngsi_ld_representation::{
    compact_key_admission::compact_key_error::CompactKeyError,
    embedded_context_admission::is_native_json_member,
    expansion_key_terms::ExpansionKeyTerms,
    redefined_members::RedefinedMember,
};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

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
/// keyed by tags and refused only for an entry holding no string, and the
/// identifiers of the relationship and vocabulary families are strings, so
/// only a Property's values and a geometry's foreign members carry keys.
fn screen_keys_in_merge_value(value: &MergeValue, at: &[JsonPointerSegment], terms: &ExpansionKeyTerms) -> Result<(), CompactKeyError> {
    match value {
        MergeValue::Property(value) => screen_keys_in_value(value, at, terms),
        MergeValue::ListProperty(values) => values
            .iter()
            .enumerate()
            .try_for_each(|(index, value)| screen_keys_in_value(value, &extended(at, JsonPointerSegment::Index(index)), terms)),
        MergeValue::GeoProperty(geometry) => screen_keys_in_geometry(geometry, at, terms),
        MergeValue::LanguageProperty(patch) => screen_language_map_patch(patch, at),
        MergeValue::Relationship(_) | MergeValue::VocabProperty(_) | MergeValue::JsonProperty(_) | MergeValue::ListRelationship(_) => Ok(()),
    }
}

/// The key rule over the `languageMap` a merge instance writes: a language
/// map, or the strings the request's `lang` keys, which hold no string when
/// written as an empty array (JSON-LD 1.1 API, Expansion Algorithm step
/// 13.7.4.2).
fn screen_language_map_patch(patch: &LanguageMapPatch, at: &[JsonPointerSegment]) -> Result<(), CompactKeyError> {
    match patch {
        LanguageMapPatch::Map(map) => screen_language_map(map, at),
        LanguageMapPatch::Untagged(strings) if strings.string_count() == 0 => Err(CompactKeyError::EmptyMapEntry {
            path: JsonPointer::from_segments(at.to_vec()),
        }),
        LanguageMapPatch::Untagged(_) => Ok(()),
    }
}
