//! Refusing a write that carries an inline Linked Entity before the JSON-LD
//! processor expands it.
//!
//! Clauses 4.5.3.2 and 4.5.22.2 keep a Relationship's `entity` and a
//! `ListRelationship`'s `entityList` for inline Linked Entity retrieval: a write
//! never carries one, and the reading of an expanded write refuses an instance
//! holding one. The typed walk declines such an instance, so the census
//! refuses it as that reading does, whether the member is typed or held under
//! a term that redefines it, and the processor is never handed an inline
//! entity to expand.

use crate::{error::ExpansionError, member_name::MemberName, term_scope::TermScope, typed_walk::instance::member_name};
use andromeda_ngsi_ld_entity::refusal::EntityRefusal;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::attribute::instance::Attribute;
use andromeda_ngsi_ld_representation::redefined_members::RedefinedMembers;
use andromeda_ngsi_ld_vocabulary::{compact::properties as compact_properties, expanded::properties};

/// Refuse the instance written under `name` in `parent` when it carries an
/// inline Linked Entity: the typed member `typed` names, or one held in
/// `redefined`.
///
/// # Errors
///
/// Returns the [`EntityRefusal::OutputOnlyMember`] the reading of the expanded
/// write refuses the instance with, naming the attribute and the member by
/// their expanded IRIs.
pub(super) fn refuse_inline_entity(
    parent: Option<&TermScope<'_>>,
    name: &str,
    typed: Option<&str>,
    redefined: &RedefinedMembers,
) -> Result<(), ExpansionError> {
    let held = redefined.iter().find_map(|member| held_inline(member.core()));
    typed.or(held).map_or(Ok(()), |member| Err(output_only(parent, name, member)))
}

/// The expanded IRI of the inline Linked Entity member `instance` carries.
pub(super) fn typed_inline(instance: &Attribute) -> Option<&'static str> {
    match instance {
        Attribute::Relationship(relationship) => relationship.entity.as_ref().map(|_entity| properties::ENTITY.as_str()),
        Attribute::ListRelationship(list_relationship) => list_relationship.entity_list.as_ref().map(|_entities| properties::ENTITY_LIST.as_str()),
        Attribute::Property(_)
        | Attribute::GeoProperty(_)
        | Attribute::VocabProperty(_)
        | Attribute::LanguageProperty(_)
        | Attribute::JsonProperty(_)
        | Attribute::ListProperty(_) => None,
    }
}

/// The expanded IRI of the inline Linked Entity member a member held under a
/// term for the core term `core` stands in the place of.
fn held_inline(core: &str) -> Option<&'static str> {
    if core == compact_properties::ENTITY {
        Some(properties::ENTITY.as_str())
    } else if core == compact_properties::ENTITY_LIST {
        Some(properties::ENTITY_LIST.as_str())
    } else {
        None
    }
}

/// The refusal of the instance written under `name` in `parent` for the member
/// of the expanded IRI `member`, the attribute named by its expanded IRI where
/// the walk expands `name` in `parent`.
fn output_only(parent: Option<&TermScope<'_>>, name: &str, member: &str) -> ExpansionError {
    let expanded = parent.and_then(|scope| member_name(scope, name).ok().flatten());
    let attribute = expanded.as_ref().map_or(name, MemberName::as_str);
    match (attribute.parse::<AttributeName>(), member.parse::<AttributeName>()) {
        (Ok(attribute), Ok(member)) => ExpansionError::Refused(EntityRefusal::OutputOnlyMember { attribute, member }),
        (Err(source), _) | (_, Err(source)) => ExpansionError::Refused(EntityRefusal::ExpandedAttributeName(source)),
    }
}
