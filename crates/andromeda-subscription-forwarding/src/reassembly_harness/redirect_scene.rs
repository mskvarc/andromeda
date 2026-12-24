//! What a scene does with the companion and the copies owed the receiver the
//! service serves.

use crate::{error::SubscriptionForwardingError, placement_terms::PlacementTerms, reassembly_harness::ReassemblyScene, reduced_copy::FilterCarriage};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;

impl ReassemblyScene {
    /// Adopt the terms the service runs under, as the tenant does before it
    /// serves a request.
    pub(crate) async fn adopt_terms_in_force(&self) -> Result<(), SubscriptionForwardingError> {
        self.adopt_carriage(FilterCarriage::for_split(self.service.federation.split_entities(None)))
            .await
    }

    /// Adopt the receiver the service serves beside `default_carriage`, as a
    /// run of the broker under the default of `splitEntities` that prescribes
    /// it did.
    pub(crate) async fn adopt_carriage(&self, default_carriage: FilterCarriage) -> Result<(), SubscriptionForwardingError> {
        let terms = PlacementTerms {
            receiver: self.service.receiver.clone(),
            default_carriage,
        };
        self.service.redirects.adopt_terms(&terms).await
    }

    /// Owe the adopted terms to the companion and to every copy placed before
    /// them, as a pass does before it sends them.
    pub(crate) async fn owe_adopted_terms(&self) -> Result<(), SubscriptionForwardingError> {
        self.service.redirects.owe_adopted_receiver(u32::MAX).await?;
        self.service.redirects.owe_adopted_terms(u32::MAX).await?;
        Ok(())
    }

    /// The notification endpoint URIs the updates of the subscription `id`
    /// wrote to the store, in the order they came.
    pub(crate) fn endpoints_written(&self, id: &Identifier) -> Vec<String> {
        self.subscriptions.endpoints_written(id)
    }
}
