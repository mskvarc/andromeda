//! A Linked Entity a peer nests under a term that redefines `entity` or
//! `entityList` (clause 4.5.23), made ready for the JSON-LD processor.
//!
//! Such a member means what JSON-LD 1.1 expansion makes of it under the term
//! it is written with (clause 5.5.7): the term's property-scoped context names
//! the Linked Entity's members (JSON-LD 1.1 section 4.1.8), and a term typed
//! `@json`, a language map or a graph container makes the member something
//! other than node objects, which no entity is. The processor alone applies
//! the term, but it reads JSON-LD alone, and an attribute written concisely
//! (clause 4.5.2.3) is a plain value to it. So the member is first read as the
//! core member is, through the compact model, and held again as the normalized
//! entities that reading gives; the processor then expands those under the
//! term, and the Linked Entities are taken out of its expansion.

use crate::{processor_request::linked_entities_literal, received_state::ReceivedRefusal};
use andromeda_ngsi_ld_model::{
    attribute::{
        inline_entity::{InlineEntity, inline_entities},
        instance::{Attribute, AttributeValue},
        one_or_many::OneOrMany,
    },
    entity::Entity,
    node_refusal::{NodeReadError, NodeRefusal, RefusedMember},
};
use andromeda_ngsi_ld_representation::{compact_node::context_reading::ContextReading, redefined_members::RedefinedMembers};
use andromeda_ngsi_ld_vocabulary::compact::properties as compact_properties;

/// Hold every Linked Entity `entity` nests under a term that redefines
/// `entity` or `entityList` as the normalized entities the compact model reads
/// it as under `reading`, at every attribute and sub-attribute and inside every
/// Linked Entity, and count them.
///
/// # Errors
///
/// Returns [`ReceivedRefusal::LinkedEntityUnread`] for a member that reads as
/// no entity, located at its core member.
pub(crate) fn normalize_held_linked_entities(entity: &mut Entity, reading: ContextReading<'_>) -> Result<usize, ReceivedRefusal> {
    entity
        .attrs
        .values_mut()
        .chain(entity.location.iter_mut())
        .chain(entity.observation_space.iter_mut())
        .chain(entity.operation_space.iter_mut())
        .try_fold(0, |count, member| Ok(count + normalize_member(member, reading)?))
}

/// The work of [`normalize_held_linked_entities`] on every instance of one
/// member. Only a Relationship nests Linked Entities under `entity` and a
/// `ListRelationship` under `entityList` (clause 4.5.23); a member held for
/// either core term elsewhere is left for the expansion to refuse, as the core
/// member is refused there.
fn normalize_member(member: &mut AttributeValue, reading: ContextReading<'_>) -> Result<usize, ReceivedRefusal> {
    member.instances_mut().try_fold(0, |count, instance| {
        let nested = match instance {
            Attribute::Relationship(relationship) => {
                normalize_inline(relationship.entity.as_mut(), reading)?
                    + normalize_held(&mut relationship.common.redefined, compact_properties::ENTITY, RefusedMember::Entity, reading)?
            }
            Attribute::ListRelationship(list) => {
                normalize_inline(list.entity_list.as_mut(), reading)?
                    + normalize_held(&mut list.common.redefined, compact_properties::ENTITY_LIST, RefusedMember::EntityList, reading)?
            }
            Attribute::Property(_)
            | Attribute::GeoProperty(_)
            | Attribute::LanguageProperty(_)
            | Attribute::VocabProperty(_)
            | Attribute::JsonProperty(_)
            | Attribute::ListProperty(_) => 0,
        };
        let below = instance.common_mut().sub_attributes.values_mut().try_fold(0, |count, sub_attribute| {
            Ok::<_, ReceivedRefusal>(count + normalize_member(sub_attribute, reading)?)
        })?;
        Ok(count + nested + below)
    })
}

/// The work of [`normalize_held_linked_entities`] inside the Linked Entities
/// an instance nests under a core term.
fn normalize_inline(entities: Option<&mut InlineEntity>, reading: ContextReading<'_>) -> Result<usize, ReceivedRefusal> {
    entities
        .into_iter()
        .flat_map(OneOrMany::iter_mut)
        .try_fold(0, |count, entity| Ok(count + normalize_held_linked_entities(entity, reading)?))
}

/// Hold every member of `held` standing for the core member `core`, which
/// `name` names, as the normalized entities the compact model reads it as.
fn normalize_held(held: &mut RedefinedMembers, core: &str, name: RefusedMember, reading: ContextReading<'_>) -> Result<usize, ReceivedRefusal> {
    held.iter_mut().filter(|member| member.core() == core).try_fold(0, |count, member| {
        let mut entities = inline_entities(reading.read(member.value().piece()), name).map_err(ReceivedRefusal::LinkedEntityUnread)?;
        let nested = normalize_inline(Some(&mut entities), reading)?;
        let normalized = linked_entities_literal(&entities).map_err(|source| {
            ReceivedRefusal::LinkedEntityUnread(NodeReadError::from(NodeRefusal::Redefined { source: Box::new(source) }).within_member(&name.to_string()))
        })?;
        member.replace_value(normalized);
        Ok(count + 1 + nested)
    })
}
