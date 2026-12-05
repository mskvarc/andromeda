//! The output members of an entity a peer sent, taken out of the entity's
//! expansion (clause 4.5.23, Table 5.2.14-1).
//!
//! A peer nests Linked Entities under a Relationship's `entity` or a
//! `ListRelationship`'s `entityList`, and a notification reports the previous
//! member `showChanges` asks for. No write carries either, so the compact
//! reading takes them out before the entity is expanded. A member written
//! under a term that redefines its core term means only what the JSON-LD
//! processor expands it to, so an entity holding such a member is expanded
//! whole, and the output members are taken out of the expansion: each Linked
//! Entity as the entity node it expands to, and each previous member as the
//! instance it was, the value member in its place beside the instance's own
//! members.

use crate::{
    assembly::instance::ExpandedMember,
    expanded_tree::{ExpandedItem, ExpandedNode},
    received_state::ReceivedRefusal,
};
use andromeda_ngsi_ld_entity::{member_shape::MemberShape, refusal::EntityRefusal};
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, time::date_time::NgsiLdDateTime};
use andromeda_ngsi_ld_model::{entity_system_times::EntitySystemTimes, node_refusal::RefusedMember};
use andromeda_ngsi_ld_vocabulary::{compact_to_expanded, expanded::properties};
use chrono::{DateTime, Utc};

/// The previous members of the attribute instances of `entity`, taken out of
/// them, as the entity node holding the instances they were, each under its
/// attribute; `None` when no instance carries one.
pub(crate) fn lift_previous(entity: &mut ExpandedNode) -> Option<ExpandedNode> {
    let mut previous = ExpandedNode {
        id: entity.id.clone(),       // clone: the lifted entity keeps its own identifier, the original stays in use
        types: entity.types.clone(), // clone: the lifted entity keeps its own types, the original stays in use
        members: Vec::new(),
    };
    for (name, items) in &mut entity.members {
        let instances: Vec<ExpandedItem> = items
            .iter_mut()
            .filter_map(|item| match item {
                ExpandedItem::Node(instance) => previous_instance(instance).map(ExpandedItem::Node),
                ExpandedItem::Value(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_) => None,
            })
            .collect();
        if !instances.is_empty() {
            previous.members.push((name.clone(), instances)); // clone: the attribute is named in both entities
        }
    }
    (!previous.members.is_empty()).then_some(previous)
}

/// The instance `instance` was before the change its previous member reports,
/// that member taken out of it: its family's value member holding the previous
/// value, beside its own members. `None` when it carries no previous member.
fn previous_instance(instance: &mut ExpandedNode) -> Option<ExpandedNode> {
    let family = instance.types.iter().find_map(|type_iri| AttributeType::from_expanded_iri(type_iri))?;
    let previous_iri = compact_to_expanded(family.previous_key())?;
    let value_iri = compact_to_expanded(family.compact_value_key())?;
    let at = instance.members.iter().position(|(name, _)| name == previous_iri)?;
    let (_, previous) = instance.members.remove(at);
    // clone: the notified instance keeps its own members beside the instance it was
    let mut members: Vec<(String, Vec<ExpandedItem>)> = instance.members.iter().filter(|(name, _)| is_own_member(name)).cloned().collect();
    members.push((value_iri.to_owned(), previous));
    Some(ExpandedNode {
        id: None,
        types: instance.types.clone(), // clone: the instance before the change is of the same family as the one notified
        members,
    })
}

/// Whether a member of an instance is one of its own members, which the
/// instance it was before a change keeps: not its value member, an output
/// member or a sub-attribute.
fn is_own_member(iri: &str) -> bool {
    match ExpandedMember::of(iri) {
        ExpandedMember::Carrier(_) | ExpandedMember::OutputOnly | ExpandedMember::SubAttribute => false,
        ExpandedMember::ObservedAt
        | ExpandedMember::ExpiresAt
        | ExpandedMember::UnitCode
        | ExpandedMember::ValueType
        | ExpandedMember::ObjectType
        | ExpandedMember::DatasetId
        | ExpandedMember::InstanceId
        | ExpandedMember::CreatedAt
        | ExpandedMember::ModifiedAt
        | ExpandedMember::DeletedAt
        | ExpandedMember::EntityIdSealed
        | ExpandedMember::EntityTypeSealed => true,
    }
}

/// The Linked Entities nested under the `entity` member of a Relationship
/// instance of `entity` or the `entityList` member of a `ListRelationship`
/// one, at every attribute and sub-attribute, taken out of them as the entity
/// nodes they expand to. Clause 4.5.23 nests them there alone: such a member
/// on an instance of another family stays, for the assembly to refuse.
///
/// # Errors
///
/// Returns [`ReceivedRefusal::NoLinkedEntityNode`] for such a member holding
/// anything but node objects.
pub(crate) fn lift_linked(entity: &mut ExpandedNode) -> Result<Vec<ExpandedNode>, ReceivedRefusal> {
    let mut lifted = Vec::new();
    for (_, items) in &mut entity.members {
        lift_from_instances(items, &mut lifted)?;
    }
    Ok(lifted)
}

/// Take the Linked Entities out of every instance among `items`.
fn lift_from_instances(items: &mut [ExpandedItem], lifted: &mut Vec<ExpandedNode>) -> Result<(), ReceivedRefusal> {
    items.iter_mut().try_for_each(|item| match item {
        ExpandedItem::Node(instance) => lift_from_instance(instance, lifted),
        ExpandedItem::Value(_) | ExpandedItem::Json(_) | ExpandedItem::List(_) | ExpandedItem::Geometry(_) => Ok(()),
    })
}

/// Take the Linked Entities out of one instance and its sub-attributes.
fn lift_from_instance(instance: &mut ExpandedNode, lifted: &mut Vec<ExpandedNode>) -> Result<(), ReceivedRefusal> {
    if let Some((inline, name)) = inline_member(instance) {
        for (_, items) in instance.members.extract_if(.., |(member, _)| member == inline) {
            items.into_iter().try_for_each(|item| linked_nodes(item, name, lifted))?;
        }
    }
    instance
        .members
        .iter_mut()
        .filter(|(name, _)| ExpandedMember::of(name) == ExpandedMember::SubAttribute)
        .try_for_each(|(_, items)| lift_from_instances(items, lifted))
}

/// The member an instance of the family `instance` declares nests Linked
/// Entities under, by its expanded name and as a refusal names it; `None` for
/// a family nesting none.
fn inline_member(instance: &ExpandedNode) -> Option<(&'static str, RefusedMember)> {
    match instance.types.iter().find_map(|type_iri| AttributeType::from_expanded_iri(type_iri))? {
        AttributeType::Relationship => Some((properties::ENTITY.as_str(), RefusedMember::Entity)),
        AttributeType::ListRelationship => Some((properties::ENTITY_LIST.as_str(), RefusedMember::EntityList)),
        AttributeType::Property
        | AttributeType::GeoProperty
        | AttributeType::LanguageProperty
        | AttributeType::VocabProperty
        | AttributeType::JsonProperty
        | AttributeType::ListProperty => None,
    }
}

/// The entity nodes one item of the member `name` names is, pushed onto
/// `lifted`.
///
/// # Errors
///
/// Returns [`ReceivedRefusal::NoLinkedEntityNode`] for an item holding
/// anything but node objects.
fn linked_nodes(item: ExpandedItem, name: RefusedMember, lifted: &mut Vec<ExpandedNode>) -> Result<(), ReceivedRefusal> {
    match item {
        ExpandedItem::Node(node) => {
            lifted.push(node);
            Ok(())
        }
        ExpandedItem::List(items) => items.into_iter().try_for_each(|item| linked_nodes(item, name, lifted)),
        ExpandedItem::Value(_) | ExpandedItem::Json(_) | ExpandedItem::Geometry(_) => Err(ReceivedRefusal::NoLinkedEntityNode { member: name }),
    }
}

/// The clause 4.8 system times an expanded entity node carries.
///
/// # Errors
///
/// Returns [`EntityRefusal::Malformed`] for a time that is not one RFC 3339
/// date-time string.
pub(crate) fn system_times(entity: &ExpandedNode) -> Result<EntitySystemTimes, EntityRefusal> {
    Ok(EntitySystemTimes {
        created_at: system_time(entity, properties::CREATED_AT.as_str(), MemberShape::CreatedAt)?,
        modified_at: system_time(entity, properties::MODIFIED_AT.as_str(), MemberShape::ModifiedAt)?,
        deleted_at: system_time(entity, properties::DELETED_AT.as_str(), MemberShape::DeletedAt)?,
    })
}

/// The time the member `iri` of `entity` holds, when it carries one.
fn system_time(entity: &ExpandedNode, iri: &str, member: MemberShape) -> Result<Option<DateTime<Utc>>, EntityRefusal> {
    let malformed = || EntityRefusal::Malformed { attribute: None, member };
    entity
        .member(iri)
        .map(|items| match items {
            [ExpandedItem::Value(value)] => value
                .as_str()
                .and_then(|text| text.parse::<NgsiLdDateTime>().ok())
                .map(NgsiLdDateTime::get)
                .ok_or_else(malformed),
            [] | [_, ..] => Err(malformed()),
        })
        .transpose()
}
