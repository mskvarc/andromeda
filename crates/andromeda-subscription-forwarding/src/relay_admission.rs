//! Which entities of an inbound notification its copy keeps, and which broker
//! decides it (clause 5.8.6).
//!
//! This broker decides the selectors of the local subscription, with split
//! entities or without. Clause 5.12 takes two `idPattern`s as matching and the
//! copy at the source then carries the registered one alone, so the source may
//! notify an entity the local pattern does not select.
//!
//! `q`, `geoQ` and `scopeQ` are decided once, by the broker the copy leaves
//! them to:
//!
//! - Without split entities the copy carries them (clause 5.8.1.4) and the
//!   source decides them on the entities it holds. Clause 5.8.6 then has the
//!   notification copied as it arrived. A notification does not carry all a
//!   filter reads, namely the entities a `rel{…}` hop crosses into, the instances
//!   the `datasetId` of the copy leaves out, and what a deletion removed, so
//!   deciding them again here would drop entities the source matched.
//! - With split entities clause 5.8.1.4 removes them from the copy, and this
//!   broker decides them on each entity as completed from its other holders.

use crate::{error::SubscriptionForwardingError, service::SubscriptionForwardingService};
use andromeda_ngsi_ld_entity::{document::EntityDocument, queried::linked_states::LinkedStates};
use andromeda_ngsi_ld_model::entity_selector::selectors_select;
use andromeda_subscription::{compiled::CompiledSubscription, matching::matches_entity_filters};
use chrono::Utc;

/// Whether a selector of the local subscription selects `document`, decided
/// as it is for a local change.
pub(crate) fn is_selected(compiled: &CompiledSubscription, document: &EntityDocument) -> bool {
    document.id().is_some_and(|id| selectors_select(&compiled.selectors, document.types(), id))
}

impl SubscriptionForwardingService {
    /// Whether the `q`, `geoQ` and `scopeQ` of the local subscription admit
    /// `completed`, an entity completed from all its holders, the entities a
    /// `rel{…}` hop crosses into read from this broker's store (clause 4.9).
    ///
    /// # Errors
    ///
    /// Propagates the store's failure to read those entities.
    pub(crate) async fn meets_filters(&self, compiled: &CompiledSubscription, completed: &EntityDocument) -> Result<bool, SubscriptionForwardingError> {
        let hopping: Vec<_> = compiled.hopping_filters().collect();
        let linked = if hopping.is_empty() {
            LinkedStates::new()
        } else {
            self.entity_query
                .linked_filter_states(&self.live_target, &[completed], &hopping, Utc::now())
                .await?
        };
        Ok(matches_entity_filters(compiled, completed, &linked))
    }
}
