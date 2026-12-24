//! Tearing down the reduced copies held at the context source a registration
//! named until it was removed (clauses 5.8.1.4 and 5.9.4) or named another
//! (clause 5.9.3).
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
//! An update that names another endpoint or tenant hands over the registration
//! as it was with the identifiers its copies had. Each copy has another
//! identifier by then and is owed its placement at the source the registration
//! names now, which the source it leaves is not waited for. That one is asked
//! again for what it did not delete as
//! [`LEFT_COPY_RETRY`](crate::update_retry::LEFT_COPY_RETRY) says, by a step of its
//! own that nobody waits for. Its address is not kept, so a copy it still holds
//! after that, or when the tenant is unloaded meanwhile, is forgotten.

use crate::{
    copy_sender::CopySender,
    copy_withdrawal::{WithdrawalFate, withdrawal_fate},
    error::SubscriptionForwardingError,
    service::SubscriptionForwardingService,
    step_runner::step_of,
    update_retry::LEFT_COPY_RETRY,
    withdrawal_ledger::CopyAbsence,
};
use andromeda_federation::subscription::SubscriptionForward;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_registration::{removal_hook::RegistrationRemovalHook, store::removed_registration::RemovedRegistration};
use futures::{
    FutureExt,
    StreamExt,
    future::{BoxFuture, join},
    stream,
};
use std::{future::ready, sync::Arc};
use thiserror::Error;
use tracing::warn;

/// What the source a registration named says of a copy it was asked to delete.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastDeletion {
    /// It holds the copy no more.
    Settled,
    /// It may still hold it.
    Open,
}

/// Why the source a registration named before is asked again.
#[derive(Debug, Clone, Copy, Error)]
#[error("the source may still hold a copy")]
struct StillHeld;

impl SubscriptionForwardingService {
    /// Delete each copy `removed` names at the source of its registration,
    /// whatever becomes of the others, answering the ones the source may still
    /// hold.
    async fn delete_at_removed(&self, removed: &RemovedRegistration) -> Vec<Identifier> {
        let RemovedRegistration { registration, forwarded } = removed;
        let deletions: Vec<_> = forwarded
            .iter()
            .map(|remote| self.delete_last(registration, remote).map(move |outcome| (remote, outcome)).boxed())
            .collect();
        stream::iter(deletions)
            .buffer_unordered(self.federation.forwarding_concurrency().get())
            .filter_map(|(remote, outcome)| {
                ready(match outcome {
                    Ok(LastDeletion::Settled) => None,
                    Ok(LastDeletion::Open) => Some(remote.clone()), // clone: the answer outlives the borrowed list
                    Err(error) => {
                        warn!(%remote, registration = %registration.id, %error, "a subscription copy at a removed registration's source could not be forgotten");
                        Some(remote.clone()) // clone: the answer outlives the borrowed list
                    }
                })
            })
            .collect()
            .await
    }

    /// Ask the source `left` names again for the copies it did not delete, until
    /// it has or [`LEFT_COPY_RETRY`] is spent, and forget those.
    async fn delete_left(&self, mut left: RemovedRegistration) -> Result<(), SubscriptionForwardingError> {
        let mut run = LEFT_COPY_RETRY.start(self.left_copy_delay.as_ref());
        // The attempt that left these is the first of the run.
        let mut outcome = Err(StillHeld);
        while run.settle(outcome, |_, _| true).await.is_continue() {
            // Put off, so the background pass does not ask the source the registration
            // names now for what it never held.
            for remote in &left.forwarded {
                self.withdrawals.postpone_withdrawal(remote).await?;
            }
            left.forwarded = self.delete_at_removed(&left).await;
            outcome = if left.forwarded.is_empty() { Ok(()) } else { Err(StillHeld) };
        }
        for remote in &left.forwarded {
            warn!(%remote, registration = %left.registration.id, "the source a registration named before did not delete a subscription copy; it is forgotten");
            self.forget_withdrawn(remote).await?;
        }
        Ok(())
    }

    /// Delete the copy `remote` at the source of the removed `registration`, and
    /// forget it when the source holds it no more.
    async fn delete_last(&self, registration: &ContextSourceRegistration, remote: &Identifier) -> Result<LastDeletion, SubscriptionForwardingError> {
        let forwarded = self
            .federation
            .forward_subscription(registration, SubscriptionForward::Delete { remote_id: remote }, CopySender::Step.deadline())
            .await;
        let Some(failure) = forwarded.failure() else {
            self.forget_withdrawn(remote).await?;
            return Ok(LastDeletion::Settled);
        };
        match withdrawal_fate(&failure) {
            WithdrawalFate::Absent => Ok(match self.forget_absent(remote).await? {
                CopyAbsence::Final => LastDeletion::Settled,
                CopyAbsence::Open => LastDeletion::Open,
            }),
            WithdrawalFate::Unasked => {
                self.forget_withdrawn(remote).await?;
                Ok(LastDeletion::Settled)
            }
            WithdrawalFate::Refused | WithdrawalFate::Open => {
                warn!(%remote, registration = %registration.id, %failure, "forwarded subscription copy could not be deleted at the source its registration named");
                Ok(LastDeletion::Open)
            }
        }
    }
}

impl RegistrationRemovalHook for SubscriptionForwardingService {
    fn moved(self: Arc<Self>, left: RemovedRegistration) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            let steps = Arc::clone(&self.steps);
            steps
                .run(step_of(async move {
                    // The source left may be down, which is no reason to keep the other
                    // one waiting.
                    let (placed, held) = join(self.visit_registration(&left.registration.id), self.delete_at_removed(&left)).await;
                    if !held.is_empty() {
                        let RemovedRegistration { registration, .. } = left;
                        let still = RemovedRegistration { registration, forwarded: held };
                        let steps = Arc::clone(&self.steps);
                        let again = step_of(async move { self.delete_left(still).await });
                        // Started and not waited for, which would keep whoever changed
                        // the registration waiting as well.
                        let _started = steps.run(again).now_or_never();
                    }
                    placed
                }))
                .await;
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
