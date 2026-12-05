//! An entity received from a peer, read into the model under the context it
//! was written in (clauses 4.3.6.6, 5.7.1.4, 5.7.2.4, 5.8.6).
//!
//! A context source answers, and a broker notifies, in compact JSON-LD spelled
//! under the context of the request it answers. Read under that context, the
//! entity becomes the context-independent model every local entity already
//! is, so answers from holders that spell one attribute differently merge on
//! the model by expanded name, and are compacted once, under the client's
//! context, for the response.
//!
//! Linked Entities a holder nested under a Relationship's `entity` or a
//! `ListRelationship`'s `entityList` (clause 4.5.23 `join=inline`) are output
//! members no write carries, so they are lifted out before the entity is
//! expanded and read the same way, each into a received state of its own; the
//! Relationship keeps its targets. An entity nesting one under a term that
//! redefines `entity` or `entityList` holds it normalized, as the compact
//! model reads it, is expanded whole by the JSON-LD processor, which alone
//! applies the term, and its Linked Entities are lifted out of the expansion.
//!
//! The previous members a notification reports under `showChanges` are output
//! members too, and no state holds them: they are lifted out of a notified
//! entity as the instances they were, and read beside it. A notified entity
//! holding any member as written is expanded whole by the JSON-LD processor,
//! which alone reads such a member, and its previous members are lifted out of
//! the expansion instead.

use crate::{
    assembly::entity_document,
    entity_expansion::EntityExpansion,
    error::ExpansionError,
    expanded_tree::ExpandedNode,
    held_linked_entity::normalize_held_linked_entities,
    normalization::Normalization,
    output_member_lifting::{lift_linked, lift_previous, system_times},
};
use andromeda_ngsi_ld_entity::{document::EntityDocument, entity_state::EntityState, refusal::EntityRefusal};
use andromeda_ngsi_ld_model::{
    attribute::{
        instance::{Attribute, AttributeValue},
        one_or_many::OneOrMany,
    },
    entity::Entity,
    entity_system_times::EntitySystemTimes,
    node_refusal::{NodeReadError, RefusedMember},
};
use derive_more::{AsMut, AsRef};
use std::{future::Future, pin::Pin};
use thiserror::Error;

/// An entity a peer answered with, in the model.
#[derive(AsMut, AsRef, Clone, Debug, PartialEq)]
pub struct ReceivedState {
    /// The entity.
    #[as_mut]
    #[as_ref]
    pub state: EntityState,
    /// Its entity-level system times.
    pub system_times: EntitySystemTimes,
    /// The Linked Entities the peer nested under its Relationships, read the
    /// same way.
    pub linked: Vec<ReceivedState>,
}

/// An entity a peer notified, in the model, its notified deletions kept
/// (clause 5.8.6): a notification reports a deleted attribute with the
/// NGSI-LD Null, which no state can hold.
#[derive(Clone, Debug, PartialEq)]
pub struct ReceivedDocument {
    /// The entity as the written document it expands to.
    pub document: EntityDocument,
    /// Its entity-level system times.
    pub system_times: EntitySystemTimes,
    /// Under `showChanges` (Table 5.2.14-1), the instances the change touched
    /// as they stood before it, each the value of its family's previous member
    /// under its attribute and `datasetId`; `None` when the peer reported no
    /// previous member.
    pub previous: Option<EntityDocument>,
}

/// Why an entity a peer sent is not read into the model.
#[derive(Debug, Error)]
pub enum ReceivedRefusal {
    /// The entity does not expand under the context it was written in.
    #[error("the entity does not expand under its context: {0}")]
    Expansion(#[from] ExpansionError),
    /// The entity expands to a document no entity can be (no `id`, no type,
    /// an NGSI-LD Null, a repeated `datasetId`).
    #[error(transparent)]
    Refused(#[from] EntityRefusal),
    /// A Linked Entity nested under a term that redefines `entity` or
    /// `entityList` expands under that term to something other than node
    /// objects, which no entity is.
    #[error("`{member}` expands to no node object under the term it is written with, where a linked entity is expected")]
    NoLinkedEntityNode {
        /// The core member the term stands for.
        member: RefusedMember,
    },
    /// A Linked Entity nested under such a term reads as no entity.
    #[error(transparent)]
    LinkedEntityUnread(NodeReadError),
}

impl EntityExpansion<'_> {
    /// Read an entity a peer answered with into the model under this
    /// expansion's context, its nested Linked Entities lifted out and read
    /// alongside it.
    ///
    /// # Errors
    ///
    /// Returns [`ReceivedRefusal`] when the entity, or one Linked Entity it
    /// nests, does not expand or is no entity.
    pub fn received(&self, entity: Entity) -> Pin<Box<dyn Future<Output = Result<ReceivedState, ReceivedRefusal>> + Send + '_>> {
        Box::pin(async move {
            let mut entity = entity;
            if self.holds_members_as_written() && normalize_held_linked_entities(&mut entity, self.context().reading())? > 0 {
                return self.received_through_processor(&entity).await;
            }
            let nested = lift_linked_entities(&mut entity);
            let system_times = EntitySystemTimes::of(&entity);
            let document = self.entity(&entity, Normalization::Entity).await?;
            let state = EntityState::try_from(document)?;
            let mut linked = Vec::with_capacity(nested.len());
            for linked_entity in nested {
                // A Linked Entity is nested at most as deep as the join that
                // reached it, which the request bounds.
                linked.push(self.received(linked_entity).await?);
            }
            Ok(ReceivedState { state, system_times, linked })
        })
    }

    /// Read an entity a peer notified into the model under this expansion's
    /// context, a first-level NGSI-LD Null kept as the deletion of its
    /// member (clause 5.8.6), and the previous members it reports lifted out
    /// and read the same way, as the instances they were.
    ///
    /// An entity holding any member as written is expanded whole by the
    /// processor, which the typed walk leaves it to anyway, so the instances
    /// its previous members were keep every own member the processor reads,
    /// one held as written included.
    ///
    /// # Errors
    ///
    /// Returns [`ReceivedRefusal::Expansion`] when the entity, or the
    /// instances its previous members were, do not expand.
    pub async fn notified(&self, entity: Entity) -> Result<ReceivedDocument, ReceivedRefusal> {
        if self.holds_members_as_written() && holds_as_written(&entity) {
            return self.notified_through_processor(&entity).await;
        }
        let mut entity = entity;
        let previous = lift_previous_instances(&mut entity);
        let document = self.entity(&entity, Normalization::MemberDeletions).await?;
        let previous = match previous {
            Some(previous) => Some(self.entity(&previous, Normalization::MemberDeletions).await?),
            None => None,
        };
        Ok(ReceivedDocument {
            document,
            system_times: EntitySystemTimes::of(&entity),
            previous,
        })
    }

    /// Whether an entity read under this expansion's context may hold a
    /// member as written: only a term that redefines its core term makes a
    /// reader hold one.
    fn holds_members_as_written(&self) -> bool {
        self.context().terms().aliases().redefines_core_terms()
    }

    /// Read an entity nesting a Linked Entity under a term that redefines
    /// `entity` or `entityList`, held normalized, as the processor expands it,
    /// every Linked Entity lifted out of the expansion and read the same way.
    async fn received_through_processor(&self, entity: &Entity) -> Result<ReceivedState, ReceivedRefusal> {
        let mut node = self.processor_entity_node(entity, Normalization::Entity).await?;
        let nested = node.as_mut().map(lift_linked).transpose()?.unwrap_or_default();
        let state = EntityState::try_from(entity_document(node).map_err(ExpansionError::Refused)?)?;
        let linked = nested.into_iter().map(received_node).collect::<Result<Vec<_>, _>>()?;
        Ok(ReceivedState {
            state,
            system_times: EntitySystemTimes::of(entity),
            linked,
        })
    }

    /// Read a notified entity holding a member as written as the processor
    /// expands it, every previous member lifted out of the expansion as the
    /// instance it was.
    async fn notified_through_processor(&self, entity: &Entity) -> Result<ReceivedDocument, ReceivedRefusal> {
        let mut node = self.processor_entity_node(entity, Normalization::MemberDeletions).await?;
        let previous = node.as_mut().and_then(lift_previous);
        Ok(ReceivedDocument {
            document: entity_document(node).map_err(ExpansionError::Refused)?,
            system_times: EntitySystemTimes::of(entity),
            previous: previous
                .map(|previous| entity_document(Some(previous)))
                .transpose()
                .map_err(ExpansionError::Refused)?,
        })
    }
}

/// The received state of a Linked Entity lifted out of an expansion, with the
/// Linked Entities it nests in turn.
pub(crate) fn received_node(mut node: ExpandedNode) -> Result<ReceivedState, ReceivedRefusal> {
    let nested = lift_linked(&mut node)?;
    let system_times = system_times(&node).map_err(ExpansionError::Refused)?;
    let state = EntityState::try_from(entity_document(Some(node)).map_err(ExpansionError::Refused)?)?;
    let linked = nested.into_iter().map(received_node).collect::<Result<Vec<_>, _>>()?;
    Ok(ReceivedState { state, system_times, linked })
}

/// Whether `entity` holds a member as written, at the entity level or in an
/// instance of any attribute or sub-attribute.
fn holds_as_written(entity: &Entity) -> bool {
    !entity.redefined.is_empty() || instances_hold_as_written(entity.attribute_members().map(|(_, member)| member))
}

/// Whether an instance of `members`, or of their sub-attributes at any depth,
/// holds a member as written.
fn instances_hold_as_written<'a>(members: impl Iterator<Item = &'a AttributeValue>) -> bool {
    members
        .flat_map(AttributeValue::instances)
        .any(|instance| !instance.common().redefined.is_empty() || instances_hold_as_written(instance.common().sub_attributes.values()))
}

/// Take every previous member out of `entity`'s attributes, as an entity
/// holding the instances they were; `None` when it reports none.
fn lift_previous_instances(entity: &mut Entity) -> Option<Entity> {
    let mut previous = Entity::builder()
        .id(entity.id.clone()) // clone: the lifted entity keeps its own identifier, the original stays in use
        .type_(entity.type_.clone()) // clone: the lifted entity keeps its own type, the original stays in use
        .build();
    for (name, member) in &mut entity.attrs {
        if let Some(lifted) = previous_member(member) {
            previous.attrs.insert(name.clone(), lifted); // clone: the map key is borrowed from the entity, so the lifted entity owns a copy
        }
    }
    previous.location = entity.location.as_mut().and_then(previous_member);
    previous.observation_space = entity.observation_space.as_mut().and_then(previous_member);
    previous.operation_space = entity.operation_space.as_mut().and_then(previous_member);
    let reports_any = !previous.attrs.is_empty() || previous.location.is_some() || previous.observation_space.is_some() || previous.operation_space.is_some();
    reports_any.then_some(previous)
}

/// The instances the previous members of one member's instances were, taken
/// out of them, in the member's shape; `None` when none carries one.
fn previous_member(member: &mut AttributeValue) -> Option<AttributeValue> {
    let mut lifted: Vec<Attribute> = member.instances_mut().filter_map(Attribute::take_previous).collect();
    match member {
        AttributeValue::Single(_) => lifted.pop().map(|instance| AttributeValue::Single(Box::new(instance))),
        AttributeValue::Multiple(_) => (!lifted.is_empty()).then_some(AttributeValue::Multiple(lifted)),
        AttributeValue::NgsiLdNull => None,
    }
}

/// Take every Linked Entity `entity` nests under a Relationship's `entity` or
/// a `ListRelationship`'s `entityList` out of it, at every attribute and
/// sub-attribute.
fn lift_linked_entities(entity: &mut Entity) -> Vec<Entity> {
    let mut lifted = Vec::new();
    let members = entity
        .attrs
        .values_mut()
        .chain(entity.location.iter_mut())
        .chain(entity.observation_space.iter_mut())
        .chain(entity.operation_space.iter_mut());
    for member in members {
        lift_from_member(member, &mut lifted);
    }
    lifted
}

/// Take the nested Linked Entities out of every instance of one member.
fn lift_from_member(member: &mut AttributeValue, lifted: &mut Vec<Entity>) {
    for instance in member.instances_mut() {
        let carried = match instance {
            Attribute::Relationship(relationship) => relationship.entity.take(),
            Attribute::ListRelationship(list) => list.entity_list.take(),
            Attribute::Property(_)
            | Attribute::GeoProperty(_)
            | Attribute::LanguageProperty(_)
            | Attribute::VocabProperty(_)
            | Attribute::JsonProperty(_)
            | Attribute::ListProperty(_) => None,
        };
        lifted.extend(carried.into_iter().flat_map(OneOrMany::into_vec));
        for sub_attribute in instance.common_mut().sub_attributes.values_mut() {
            lift_from_member(sub_attribute, lifted);
        }
    }
}
