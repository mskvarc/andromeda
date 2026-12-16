//! Tearing down the reduced copies held at a removed registration's context
//! source (clauses 5.8.1.4 and 5.9.4).
//!
//! The store removes the records of a registration's copies together with the
//! registration and returns them with the registration as it removed it, so
//! each copy is deleted at the context source that registration names. The
//! asynchronous `noLongerMatching` notification the removal also triggers then
//! finds no record left and does nothing.

use crate::service::SubscriptionForwardingService;
use andromeda_federation::subscription::{SubscriptionForward, SubscriptionForwardAdmission};
use andromeda_registration::{removal_hook::RegistrationRemovalHook, store::removed_registration::RemovedRegistration};
use futures::future::BoxFuture;
use tracing::warn;

impl RegistrationRemovalHook for SubscriptionForwardingService {
    fn removed<'life0, 'life1, 'async_trait>(&'life0 self, removed: &'life1 RemovedRegistration) -> BoxFuture<'async_trait, ()>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            let registration = &removed.registration;
            for copy in &removed.forwarded {
                let forwarded = self
                    .federation
                    .forward_subscription(
                        registration,
                        SubscriptionForward::Delete {
                            remote_id: &copy.remote_subscription,
                        },
                    )
                    .await;
                if forwarded.admission == SubscriptionForwardAdmission::Forwarded
                    && let Some(failure) = forwarded.failure()
                {
                    warn!(subscription = %copy.local_subscription, registration = %registration.id, %failure, "forwarded subscription copy could not be deleted at the removed registration's source");
                }
                if let Err(error) = self.router.unregister(&copy.remote_subscription).await {
                    warn!(subscription = %copy.local_subscription, remote = %copy.remote_subscription, %error, "forwarded subscription copy route could not be removed");
                }
            }
        })
    }
}
