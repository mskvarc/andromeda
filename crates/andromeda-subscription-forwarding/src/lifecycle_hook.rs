//! The lifecycle of a local subscription as the distributed side follows it
//! (clauses 5.8.1.4, 5.8.2.4 and 5.8.5.4).
//!
//! Each moment starts a step of the subscription, which the
//! [`StepRunner`](crate::step_runner::StepRunner) runs apart from the request
//! that reported it. What a step does not finish, because a source did not
//! answer or the process stopped, is owed and taken up by the tenant's
//! background pass.

use crate::{error::SubscriptionForwardingError, participation::stays_local, service::SubscriptionForwardingService, step_runner::step_of};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::{
    error::SubscriptionError,
    forwarding_hook::{ForwardedCopy, SubscriptionForwardingHook, SubscriptionTeardown},
    subscription_invariant::SubscriptionInvariant,
};
use chrono::Utc;
use futures::future::BoxFuture;
use std::sync::Arc;
use tracing::debug;

impl SubscriptionForwardingService {
    /// Follow the expiry of `local` (clause 5.8.1.4) by withdrawing its
    /// companion and every forwarded copy, unless a step that ran between the
    /// committed expiry and this one changed the subscription: an update that
    /// made it active again keeps what it placed, and a deletion has torn
    /// everything down already.
    async fn follow_expiry(&self, local: &Identifier) -> Result<(), SubscriptionForwardingError> {
        let withdrawn = self.withdraw_expired(local).await?;
        self.delete_at_sources(local, &withdrawn).await;
        Ok(())
    }

    /// Withdraw the companion and every copy of an expired `local`, answering
    /// the copies to delete at their sources.
    async fn withdraw_expired(&self, local: &Identifier) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        let _step = self.lifecycle_steps.async_lock(local.clone()).await;
        let Some(state) = self.mappings.companion_of(local).await? else {
            debug!(subscription = %local, "expired subscription was deleted before its withdrawal");
            return Ok(Vec::new());
        };
        match self.lookup.get(&self.live_target, local).await? {
            Some(stored) if stays_local(&stored.subscription, Utc::now()) => self.withdraw(local, &state).await,
            Some(_) | None => {
                debug!(subscription = %local, "expired subscription was made active again or deleted; nothing is withdrawn");
                Ok(Vec::new())
            }
        }
    }

    /// What tearing `local` down involves, read from the mappings while they
    /// still exist.
    async fn standing_elsewhere(&self, local: &Identifier) -> Result<SubscriptionTeardown, SubscriptionForwardingError> {
        Ok(SubscriptionTeardown {
            companion: self.mappings.companion_of(local).await?.and_then(|state| state.id),
            forwarded: self.mappings.forwarded_of(local).await?,
        })
    }
}

impl SubscriptionForwardingHook for SubscriptionForwardingService {
    fn written(self: Arc<Self>, id: Identifier) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let steps = Arc::clone(&self.steps);
            steps.run(step_of(async move { self.follow_subscription(&id).await })).await;
        })
    }

    fn teardown_of<'life0, 'life1, 'async_trait>(
        &'life0 self,
        id: &'life1 Identifier,
    ) -> BoxFuture<'async_trait, Result<SubscriptionTeardown, SubscriptionError>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move { self.standing_elsewhere(id).await.map_err(into_subscription_error) })
    }

    fn deleted(self: Arc<Self>, id: Identifier, teardown: SubscriptionTeardown) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let steps = Arc::clone(&self.steps);
            steps
                .run(step_of(async move {
                    self.tear_down(&id, &teardown).await;
                    Ok(())
                }))
                .await;
        })
    }

    fn expired(self: Arc<Self>, id: Identifier) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let steps = Arc::clone(&self.steps);
            steps.run(step_of(async move { self.follow_expiry(&id).await })).await;
        })
    }
}

/// Report a distributed-side failure through the hook's error type.
fn into_subscription_error(error: SubscriptionForwardingError) -> SubscriptionError {
    match error {
        SubscriptionForwardingError::Subscription(inner) => inner,
        // Saturation stays saturation across the boundary so it is still shed as
        // a 503 rather than folded into a persistence fault.
        SubscriptionForwardingError::StoreSaturated => SubscriptionError::StoreSaturated,
        SubscriptionForwardingError::StoreUnavailable => SubscriptionError::StoreUnavailable,
        SubscriptionForwardingError::Persistence(failure) => SubscriptionError::from(failure),
        SubscriptionForwardingError::JsonLd(error) => SubscriptionError::JsonLd(error),
        SubscriptionForwardingError::Representation(error) => SubscriptionError::Representation(error),
        other @ (SubscriptionForwardingError::Federation(_)
        | SubscriptionForwardingError::Registration(_)
        | SubscriptionForwardingError::Entity(_)
        | SubscriptionForwardingError::UnknownSubscription { .. }
        | SubscriptionForwardingError::Internal(_)) => {
            tracing::error!(error = %other, "the distributed side of a subscription failed");
            SubscriptionInvariant::DistributedSide.into()
        }
    }
}
