//! Tearing down the reduced copies held at the context source a registration
//! named until it was removed (clauses 5.8.1.4 and 5.9.4).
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
//!
//! That one may name another source, which can hold a subscription of its own
//! under an identifier the source before assigned to its copy (clause 5.2.12). So
//! no deletion is owed for a copy under such an identifier once its registration is
//! removed. Its source is asked for it once, here, and it is forgotten whatever the
//! answer is.
//!
//! An update that names another source leaves copies at the one before as well,
//! which [`moved_registration`](crate::moved_registration) sees to.

use crate::{
    copy_sender::CopySender,
    copy_withdrawal::{WithdrawalFate, withdrawal_fate},
    error::SubscriptionForwardingError,
    left_copies::{LateArrival, LeftCopy},
    minted_subscription_id::IdentifierOrigin,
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

/// What the source a registration named says of a copy it was asked to delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastDeletion {
    /// It deleted the copy.
    Confirmed,
    /// It answered that it holds none.
    Absent,
    /// It is never asked to delete one.
    Unasked,
    /// It may still hold it.
    Open,
}

impl SubscriptionForwardingService {
    /// Delete each copy `removed` names at the source of its registration,
    /// whatever becomes of the others.
    async fn delete_at_removed(&self, removed: &RemovedRegistration) {
        let RemovedRegistration { registration, forwarded } = removed;
        let deletions: Vec<_> = forwarded
            .iter()
            .map(|remote| self.delete_removed(registration, remote).map(move |outcome| (remote, outcome)).boxed())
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
    /// forget it when that source holds it no more.
    async fn delete_removed(&self, registration: &ContextSourceRegistration, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        match IdentifierOrigin::of(remote) {
            IdentifierOrigin::Assigned => return self.delete_unowed(registration, remote).await,
            IdentifierOrigin::Minted => {}
        }
        match self.delete_last(registration, remote).await {
            LastDeletion::Confirmed => self.forget_withdrawn(remote).await,
            LastDeletion::Absent => self.forget_absent(remote).await,
            LastDeletion::Unasked => self.forget_unless_left(remote).await,
            LastDeletion::Open => Ok(()),
        }
    }

    /// Delete the copy `remote`, whose source assigned it that identifier, at that
    /// source, which `before` names and no registration may name any more. Nothing
    /// is owed for it, since another source would be asked, so it is asked for once
    /// and its route goes whatever the answer is.
    ///
    /// # Errors
    ///
    /// Propagates the failure to forget the route, once the source was asked.
    async fn delete_unowed(&self, before: &ContextSourceRegistration, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        // Before the source is waited for, since another one may come to assign the
        // same identifier meanwhile.
        let forgotten = self.forget_route(remote).await;
        self.delete_last(before, remote).await;
        forgotten
    }

    /// Ask the source `registration` names, which nobody can ask later, to delete
    /// the copy `remote`.
    pub(crate) async fn delete_last(&self, registration: &ContextSourceRegistration, remote: &Identifier) -> LastDeletion {
        let forwarded = self
            .federation
            .forward_subscription(registration, SubscriptionForward::Delete { remote_id: remote }, CopySender::Step.deadline())
            .await;
        let Some(failure) = forwarded.failure() else {
            return LastDeletion::Confirmed;
        };
        match withdrawal_fate(&failure) {
            WithdrawalFate::Absent => LastDeletion::Absent,
            WithdrawalFate::Unasked => LastDeletion::Unasked,
            WithdrawalFate::Refused | WithdrawalFate::Open => {
                warn!(%remote, registration = %registration.id, %failure, "forwarded subscription copy could not be deleted at the source its registration named");
                LastDeletion::Open
            }
        }
    }
}

impl RegistrationRemovalHook for SubscriptionForwardingService {
    fn moved(self: Arc<Self>, left: RemovedRegistration) -> BoxFuture<'static, ()> {
        let RemovedRegistration {
            registration: before,
            forwarded,
        } = left;
        let copies: Vec<LeftCopy> = forwarded
            .into_iter()
            .map(|remote| self.left_copies.take(remote, LateArrival::AsRecorded))
            .collect();
        Box::pin(async move {
            let steps = Arc::clone(&self.steps);
            steps.run(step_of(self.follow_move(before, copies))).await;
        })
    }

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
