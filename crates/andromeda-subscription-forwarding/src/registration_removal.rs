//! Tearing down the reduced copies held at a removed registration's context
//! source (clauses 5.8.1.4 and 5.9.4).
//!
//! The store removes the records of a registration's copies together with the
//! registration, owes each copy its deletion, and returns the identifier of each
//! with the registration as it removed it. So each copy is deleted at the
//! context source that registration names, whose endpoint and credentials are
//! known here for the last time. The asynchronous `noLongerMatching`
//! notification the removal also triggers then finds no record left and does
//! nothing.
//!
//! A copy its source does not delete is left to the background pass, which finds
//! no registration to ask it through and forgets the copy, or deletes it when a
//! registration was created again under the same identifier.

use crate::{
    copy_withdrawal::{WithdrawalFate, withdrawal_fate},
    error::SubscriptionForwardingError,
    service::SubscriptionForwardingService,
    step_runner::step_of,
};
use andromeda_federation::subscription::SubscriptionForward;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_registration::{removal_hook::RegistrationRemovalHook, store::removed_registration::RemovedRegistration};
use futures::{FutureExt, StreamExt, future::BoxFuture, stream};
use std::{future::ready, sync::Arc};
use tracing::warn;

impl SubscriptionForwardingService {
    /// Delete each copy `removed` names at the source of its registration,
    /// whatever becomes of the others.
    async fn delete_at_removed(&self, removed: &RemovedRegistration) {
        let RemovedRegistration { registration, forwarded } = removed;
        let deletions: Vec<_> = forwarded
            .iter()
            .map(|remote| self.delete_last(registration, remote).map(move |outcome| (remote, outcome)).boxed())
            .collect();
        stream::iter(deletions)
            .buffer_unordered(self.federation.forwarding_concurrency().get())
            .for_each(|(remote, outcome)| {
                if let Err(error) = outcome {
                    warn!(%remote, registration = %registration.id, %error, "a subscription copy at a removed registration's source could not be forgotten");
                }
                ready(())
            })
            .await;
    }

    /// Delete the copy `remote` at the source of the removed `registration`, and
    /// forget it when the source holds it no more.
    async fn delete_last(&self, registration: &ContextSourceRegistration, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        let forwarded = self
            .federation
            .forward_subscription(registration, SubscriptionForward::Delete { remote_id: remote })
            .await;
        match forwarded.failure() {
            Some(failure) if withdrawal_fate(&failure) != WithdrawalFate::Ended => {
                warn!(%remote, registration = %registration.id, %failure, "forwarded subscription copy could not be deleted at the removed registration's source");
                Ok(())
            }
            Some(_) | None => self.forget_withdrawn(remote).await,
        }
    }
}

impl RegistrationRemovalHook for SubscriptionForwardingService {
    fn removed(self: Arc<Self>, removed: RemovedRegistration) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let steps = Arc::clone(&self.steps);
            steps
                .run(step_of(async move {
                    self.delete_at_removed(&removed).await;
                    Ok(())
                }))
                .await;
        })
    }
}
