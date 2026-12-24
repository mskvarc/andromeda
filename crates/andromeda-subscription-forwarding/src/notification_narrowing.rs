//! Narrowing a re-assembled entity to what the local subscription delivers
//! (clause 5.8.6): the instances of its `datasetId`, and of those the members
//! of its `notification.attributes`, `pick` and `omit`.
//!
//! The source narrowed its part to the `datasetId` its copy names, but the
//! other holders of a split entity answer every instance they hold, and a copy
//! owed an update may name another one. The subscription's filters read the
//! entity before it is narrowed: a `datasetId` selects what a notification
//! includes and not what a `q` is decided on.

use crate::error::SubscriptionForwardingError;
use andromeda_entity::query::{attribute_expansion::AttributeExpansions, attribute_projection::narrow_compact_entity};
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, slot::Slot};
use andromeda_ngsi_ld_expansion::received_state::ReceivedDocument;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, scope::presence::ScopePresence};
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_subscription::compiled::CompiledSubscription;

/// `part` with the instances of the local subscription's `datasetId` alone, or
/// `None` when its `pick` and `omit` then leave no member of it to notify of.
///
/// An attribute reported deleted as a whole names no dataset and stays, and
/// the deletion of an entity is notified by its `deletedAt` whatever is left of
/// its attributes.
pub(crate) fn notified_part(mut part: ReceivedDocument, compiled: &CompiledSubscription) -> Option<ReceivedDocument> {
    let rule = compiled.selection_rule();
    part.document.attributes_mut().retain(|_, member| match member {
        AttributeMember::Remove => true,
        AttributeMember::Instances(instances) => {
            instances.retain(|instance| rule.keeps_instance(instance.dataset_id()));
            !instances.is_empty()
        }
    });
    let keeps_a_member = part.system_times.deleted_at.is_some()
        || compiled
            .notified_members
            .projected
            .admits(part.document.attributes().keys().map(AttributeName::as_str), scope_presence(&part.document));
    keeps_a_member.then_some(part)
}

/// Whether `document` holds a scope, which a deleted one does not.
fn scope_presence(document: &EntityDocument) -> ScopePresence {
    match document.scope().and_then(Slot::as_set) {
        Some(_) => ScopePresence::Held,
        None => ScopePresence::Absent,
    }
}

/// Narrow one re-assembled entity to what the local subscription delivers
/// (clause 5.8.6 `notification.attributes`, `pick` and `omit`), the same
/// clause 4.21 projection a query applies, so a subscriber sees the entity a
/// query under the same selection would show.
pub(crate) async fn narrow_entity(
    entity: &mut Entity,
    compiled: &CompiledSubscription,
    expansions: &mut AttributeExpansions<'_>,
) -> Result<(), SubscriptionForwardingError> {
    narrow_compact_entity(entity, compiled.list_in_force(), expansions).await?;
    Ok(())
}
