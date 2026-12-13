//! Bounded subscription expiry policy operations.

use crate::{error::SubscriptionError, lifecycle::SubscriptionService, variant::SubscriptionVariant};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use chrono::{DateTime, Utc};
use std::sync::Arc;

/// Result of one bounded expiry execution.
#[derive(Debug, Eq, PartialEq)]
pub struct SubscriptionExpiryOutcome {
    /// Identifiers transitioned to expired status.
    pub expired: Vec<Identifier>,
}

/// Independently scheduled expiry operation for one subscription variant.
pub struct SubscriptionExpiry<V: SubscriptionVariant> {
    /// The branch whose due subscriptions are expired.
    target: ContextTarget,
    /// Applies the expiry transition and publishes each change.
    service: Arc<SubscriptionService<V>>,
}

impl<V> SubscriptionExpiry<V>
where
    V: SubscriptionVariant,
{
    /// Construct expiry around the policy service that owns lifecycle semantics.
    #[must_use]
    pub const fn new(target: ContextTarget, service: Arc<SubscriptionService<V>>) -> SubscriptionExpiry<V> {
        SubscriptionExpiry { target, service }
    }

    /// Transition every due subscription at the supplied cutoff and publish each change.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionError::Persistence`] when the store cannot apply
    /// the expiry transition; no change is published in that case.
    pub async fn execute(&self, cutoff: DateTime<Utc>) -> Result<SubscriptionExpiryOutcome, SubscriptionError> {
        let expired = self.service.expire_due(&self.target, cutoff).await?;
        Ok(SubscriptionExpiryOutcome { expired })
    }
}
