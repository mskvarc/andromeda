//! What a deletion needs to know about the entity it removes, short of its
//! payload.
//!
//! Clause 5.6.6 removes an entity's current state. The deletion's own effect
//! and its Temporal Evolution need only the entity's types, the identity and
//! family of every attribute instance it held, and whether it held a Scope:
//! the tombstones of clauses 4.5.7 and 4.5.8 and the change clause 5.8.6
//! notifies are stated over those. The state itself is needed only by a
//! subscription the deletion can notify, which renders and filters the removed
//! state, so a deletion no subscription can be owed reads the outline instead
//! of a state that may run to gigabytes once decoded.

use crate::error::EntityError;
use andromeda_context_commit::entity_version::EntityVersion;
use andromeda_ngsi_ld_entity::reads::{attribute_change::deleted_instances, attribute_instance_key::AttributeInstanceKey};
use andromeda_ngsi_ld_lexicon::{attribute_type::AttributeType, entity_type_name::EntityTypeName, scope::presence::ScopePresence};
use andromeda_ngsi_ld_model::entity_change::{EntityChange, EntityLifecycle};

/// The entity a deletion removes, as far as the deletion itself reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletionOutline {
    /// The types the entity carried, which subscriptions select it by.
    pub types: Vec<EntityTypeName>,
    /// Every attribute instance the entity held, with its family.
    pub instances: Vec<(AttributeInstanceKey, AttributeType)>,
    /// Whether the entity held a Scope (clause 4.18).
    pub scope: ScopePresence,
    /// The version the entity stood at when the outline was read, which the
    /// deletion holds against: an instance written after the read moves it,
    /// and the deletion is outlined again rather than leaving that instance
    /// without a tombstone.
    pub version: EntityVersion,
}

impl DeletionOutline {
    /// The change deleting the entity makes (clause 5.8.6): the entity
    /// deleted, with every instance it held.
    pub(crate) fn change(&self) -> EntityChange {
        // clone: the change owns the identities the outline lists
        EntityChange::new(EntityLifecycle::Deleted, deleted_instances(self.instances.iter().map(|(key, _)| key.clone())))
    }
}

/// Whether any subscription a deletion can notify exists in the context the
/// deletion runs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeletionWatchers {
    /// No active, change-driven entity subscription listens for
    /// `entityDeleted` or `attributeDeleted`.
    None,
    /// At least one subscription may be owed a deletion's notification.
    Possible,
}

impl DeletionWatchers {
    /// What the shared store's watcher probe answered, a failed probe taken
    /// as [`DeletionWatchers::Possible`]: an uncertain answer costs reading
    /// the removed state, never a notification.
    pub(crate) fn probed(answer: Result<DeletionWatchers, EntityError>) -> DeletionWatchers {
        answer.unwrap_or_else(|error| {
            tracing::warn!(%error, "the deletion-watcher probe failed; the deletion reads the removed state");
            DeletionWatchers::Possible
        })
    }
}
