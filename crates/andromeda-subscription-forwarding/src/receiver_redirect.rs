//! Sending the companions and copies owed an update the subscription as it
//! stands and the receiver this broker serves.
//!
//! Clause 5.8.1.4 sets the notification endpoint of a copy "to that of the
//! local Broker", and the companion notifies the same receiver. A receiver
//! that changed under a placed companion or copy leaves it notifying a path
//! this broker no longer serves, so every notification it sends is refused
//! and the local subscription hears nothing from that source. The tenant
//! adopts the current receiver before it serves a request, which makes every
//! companion and copy placed before a change owe the new one, and its
//! background pass updates each one owed. A copy whose source gave no verdict
//! on an update of the local subscription is owed that update and reached by
//! the same pass.
//!
//! A companion is updated as an update of the local subscription updates it.
//! A copy is updated at its source as every update of it is, the whole
//! reduction sent again with the receiver in its notification endpoint.

use crate::{
    copy_update::UPDATE_RETRY,
    error::SubscriptionForwardingError,
    participation::stays_local,
    redirect_ledger::{OwedRedirect, RedirectTarget},
    service::SubscriptionForwardingService,
};
use andromeda_ngsi_ld_model::subscription::Subscription;
use andromeda_subscription::{deleted_members::DeletedMembers, forwarding_hook::ForwardedCopy};
use chrono::Utc;
use tracing::{debug, warn};

/// The companions, and separately the copies, one pass updates at most. The
/// passes that follow work through a longer backlog.
const REDIRECT_PAGE: u32 = 100;

impl SubscriptionForwardingService {
    /// Update every companion and copy whose update has fallen due, up to
    /// [`REDIRECT_PAGE`] of each, the longest overdue first.
    ///
    /// One that cannot be updated is logged and made due again after
    /// [`UPDATE_RETRY`], and the pass goes on with the next one.
    ///
    /// # Errors
    ///
    /// Propagates the redirect ledger's failure to read the overdue updates.
    pub async fn redirect_overdue(&self) -> Result<(), SubscriptionForwardingError> {
        for owed in self.redirects.overdue_redirects(REDIRECT_PAGE).await? {
            if let Err(error) = Box::pin(self.redirect(&owed)).await {
                warn!(subscription = %owed.local, target = ?owed.target, %error, "a companion or copy owed an update could not be updated");
                if let Err(error) = self.redirects.postpone_redirect(&owed.local, &owed.target, UPDATE_RETRY).await {
                    warn!(subscription = %owed.local, target = ?owed.target, %error, "an owed update could not be postponed");
                }
            }
        }
        Ok(())
    }

    /// Update what `owed` names, as one lifecycle step of its local
    /// subscription.
    ///
    /// A subscription that no longer exists has taken its companion and copies
    /// with it. One out of distributed operations has them withdrawn by its
    /// expiry, so the update is postponed rather than sent.
    async fn redirect(&self, owed: &OwedRedirect) -> Result<(), SubscriptionForwardingError> {
        let _step = self.lifecycle_steps.async_lock(owed.local.clone()).await;
        let Some(stored) = self.lookup.get(&self.live_target, &owed.local).await? else {
            debug!(subscription = %owed.local, "a redirect names a subscription that no longer exists");
            return Ok(());
        };
        if stays_local(&stored.subscription, Utc::now()) {
            debug!(subscription = %owed.local, "a redirect names a subscription out of distributed operations");
            return self.redirects.postpone_redirect(&owed.local, &owed.target, UPDATE_RETRY).await;
        }
        match &owed.target {
            RedirectTarget::Companion => self.redirect_companion(&stored.subscription).await,
            RedirectTarget::Copy(copy) => self.redirect_copy(&stored.subscription, copy).await,
        }
    }

    /// Update the companion of `subscription` to notify the current receiver.
    /// A companion the store no longer holds is provisioned again, notifying
    /// that receiver, with the copies it calls for.
    async fn redirect_companion(&self, subscription: &Subscription) -> Result<(), SubscriptionForwardingError> {
        if self.update_companion(subscription).await?.is_none() {
            self.create_companion(subscription, &[]).await?;
        }
        Ok(())
    }

    /// Update `copy` of `subscription` at its source.
    async fn redirect_copy(&self, subscription: &Subscription, copy: &ForwardedCopy) -> Result<(), SubscriptionForwardingError> {
        let Some(registration) = self.stored_registration(&copy.registration).await? else {
            debug!(subscription = %subscription.id, registration = %copy.registration, "a redirect names a registration that no longer exists");
            return Ok(());
        };
        self.follow_copy(subscription, &registration, copy, &DeletedMembers::default()).await
    }
}
