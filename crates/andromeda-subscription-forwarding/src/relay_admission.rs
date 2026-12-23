//! Which entities of an inbound notification its copy keeps, and which broker
//! decides it (clause 5.8.6).
//!
//! This broker decides the selectors of the local subscription, with split
//! entities or without. Clause 5.12 takes two `idPattern`s as matching and the
//! copy at the source then carries the registered one alone, so the source may
//! notify an entity the local pattern does not select.
//!
//! `q`, `geoQ` and `scopeQ` are decided once, by the broker that can:
//!
//! - Without split entities the copy carries them (clause 5.8.1.4) and the
//!   source decides them on the entities it holds. Clause 5.8.6 then has the
//!   notification copied as it arrived. A notification does not carry all a
//!   filter reads, namely the entities a `rel{…}` hop crosses into, the instances
//!   the `datasetId` of the copy leaves out, and what a deletion removed, so
//!   deciding them again here would drop entities the source matched. A copy
//!   whose source's version lacks one of them does not carry it, and this broker
//!   decides them on what was notified.
//! - A copy owed an update may carry other filters than the subscription holds,
//!   or none, so until its source took the update this broker decides them on
//!   what was notified too, and with them whether the subscription asks for the
//!   change at all, as far as a notification tells it. The notification names
//!   neither the Attribute that changed nor what became of it, except that an
//!   entity or an Attribute was deleted. So an entity that holds none of the
//!   watched Attributes, a deletion the triggers leave out, and an entity still
//!   standing for a subscription to deletions alone are dropped, and a change of
//!   an Attribute the subscription stopped watching is delivered until then when
//!   the entity holds a watched one as well.
//! - With split entities clause 5.8.1.4 removes them from the copy, and this
//!   broker decides them on each entity as completed from its other holders.

use crate::{error::SubscriptionForwardingError, service::SubscriptionForwardingService};
use andromeda_ngsi_ld_entity::{
    document::{EntityDocument, attribute_member::AttributeMember, written_value::ValueSlot},
    queried::linked_states::LinkedStates,
};
use andromeda_ngsi_ld_expansion::received_state::ReceivedDocument;
use andromeda_ngsi_ld_model::{entity_selector::selectors_select, notification::NotificationTrigger};
use andromeda_subscription::{compiled::CompiledSubscription, matching::matches_entity_filters};
use chrono::Utc;

/// Whether a selector of the local subscription selects `document`, decided
/// as it is for a local change.
pub(crate) fn is_selected(compiled: &CompiledSubscription, document: &EntityDocument) -> bool {
    document.id().is_some_and(|id| selectors_select(&compiled.selectors, document.types(), id))
}

/// Whether `member` reports the deletion of an Attribute or of an instance of
/// one (clause 5.8.6).
fn reports_deletion(member: &AttributeMember) -> bool {
    match member {
        AttributeMember::Remove => true,
        AttributeMember::Instances(instances) => instances.iter().any(|instance| matches!(instance.value(), ValueSlot::Remove(_))),
    }
}

/// Whether the change `part` reports may be one the local subscription asks to
/// be notified of (Table 5.2.12-1 `notificationTrigger` and
/// `watchedAttributes`); `false` only when what was notified rules it out.
///
/// The deletion of an entity deletes every Attribute it held, and is reported
/// without them unless previous values are (clause 5.8.6), so it is not judged
/// by the watched Attributes. A periodic notification reports no change.
pub(crate) fn may_be_asked_for(compiled: &CompiledSubscription, part: &ReceivedDocument) -> bool {
    if compiled.time_interval_secs.is_some() {
        return true;
    }
    let asks_for = |triggers: &[NotificationTrigger]| compiled.triggers.iter().any(|trigger| triggers.contains(trigger));
    if part.system_times.deleted_at.is_some() {
        return asks_for(&[NotificationTrigger::EntityDeleted, NotificationTrigger::AttributeDeleted]);
    }
    let attributes = part.document.attributes();
    let watched = compiled
        .watched_attrs
        .as_ref()
        .is_none_or(|watched| attributes.keys().any(|name| watched.contains(name.as_str())));
    let raised = asks_for(&[
        NotificationTrigger::EntityCreated,
        NotificationTrigger::AttributeCreated,
        NotificationTrigger::AttributeUpdated,
    ]) || (attributes.values().any(reports_deletion) && asks_for(&[NotificationTrigger::AttributeDeleted]));
    watched && raised
}

impl SubscriptionForwardingService {
    /// Whether the `q`, `geoQ` and `scopeQ` of the local subscription admit
    /// `document`, the entities a `rel{…}` hop crosses into read from this
    /// broker's store (clause 4.9).
    ///
    /// # Errors
    ///
    /// Propagates the store's failure to read those entities.
    pub(crate) async fn meets_filters(&self, compiled: &CompiledSubscription, document: &EntityDocument) -> Result<bool, SubscriptionForwardingError> {
        let hopping: Vec<_> = compiled.hopping_filters().collect();
        let linked = if hopping.is_empty() {
            LinkedStates::new()
        } else {
            self.entity_query
                .linked_filter_states(&self.live_target, &[document], &hopping, Utc::now())
                .await?
        };
        Ok(matches_entity_filters(compiled, document, &linked))
    }
}
