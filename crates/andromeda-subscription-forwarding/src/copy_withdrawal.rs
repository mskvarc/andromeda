//! Withdrawing copies from their context sources (clauses 5.8.1.4 and 5.8.5.4),
//! and the whole distributed side of a subscription that takes no part in
//! distributed operations any more.
//!
//! A copy is owed its deletion before its source is asked for it, and stays
//! owed it until the source has deleted it or answered that it holds none. A
//! source that cannot be reached when a subscription is deleted, expires or
//! stops matching is so asked again, and nothing it still notifies under the
//! copy reaches the subscriber. The answer that it holds none counts once no
//! request can bring it the copy any more, and once no other source is asked for
//! the same copy ([`left_copies`](crate::left_copies)). An identifier the source
//! assigned to its copy names that copy at no other source, so no other is asked
//! about it.

use crate::{
    copy_sender::CopySender,
    error::SubscriptionForwardingError,
    mapping::CompanionState,
    minted_subscription_id::IdentifierOrigin,
    service::SubscriptionForwardingService,
    source_verdict::SourceVerdict,
    withdrawal_ledger::{CopyAbsence, WithdrawalStanding},
};
use andromeda_federation::{
    subscription::{SubscriptionForward, SubscriptionForwardAdmission},
    subscription_forward_failure::SubscriptionForwardFailure,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::{
    error::SubscriptionError,
    forwarding_hook::{ForwardedCopy, SubscriptionTeardown},
};
use futures::{FutureExt, StreamExt, stream};
use http::StatusCode;
use std::future::ready;
use tracing::{debug, warn};

/// What a deletion that failed says of the copy it was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WithdrawalFate {
    /// The source holds no such copy.
    Absent,
    /// The source is never asked to delete one.
    Unasked,
    /// The source takes no deletion at all, so it goes on holding the copy.
    Refused,
    /// The source may delete it another time.
    Open,
}

/// What `failure` makes of a withdrawal.
///
/// A 404 says the source holds none (clause 5.8.5.4), and so does a 410 (RFC
/// 9110 section 15.5.11). A 405 and a 501 refuse the method whatever copy it
/// names (RFC 9110 sections 15.5.6 and 15.6.2). A registration that does not
/// advertise the deletion of subscriptions, and one that loops back into this
/// broker, are never sent one.
pub(crate) fn withdrawal_fate(failure: &SubscriptionForwardFailure) -> WithdrawalFate {
    match failure {
        SubscriptionForwardFailure::Answered(answer) => match StatusCode::from_u16(answer.status) {
            Ok(StatusCode::NOT_FOUND | StatusCode::GONE) => WithdrawalFate::Absent,
            Ok(StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED) => WithdrawalFate::Refused,
            Ok(_) | Err(_) => WithdrawalFate::Open,
        },
        SubscriptionForwardFailure::Transport(_) => WithdrawalFate::Open,
        SubscriptionForwardFailure::LoopDetected | SubscriptionForwardFailure::NotAdvertised => WithdrawalFate::Unasked,
    }
}

impl SubscriptionForwardingService {
    /// Withdraw the copy of `local` at `registration`, and the one claimed to
    /// take its place.
    ///
    /// # Errors
    ///
    /// Propagates the ledger and router failures.
    pub(crate) async fn withdraw_copy(
        &self,
        local: &Identifier,
        registration: &ContextSourceRegistration,
        sender: CopySender,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let mut verdict = SourceVerdict::Ruled;
        for copy in self.withdrawals.withdraw_copy(local, &registration.id).await? {
            verdict = verdict.and(self.delete_withdrawn(registration, &copy.remote_subscription, sender).await?);
        }
        Ok(verdict)
    }

    /// Take every copy of `local`, whose row still exists, from the mappings and
    /// delete its companion, as part of a step of `local`, answering the copies
    /// to delete at their sources.
    ///
    /// Nothing is owed the companion after it, so `local` stays without both
    /// until an update brings it back into distributed operations.
    ///
    /// # Errors
    ///
    /// Propagates the ledger failures and the failure to delete the companion.
    pub(crate) async fn withdraw(&self, local: &Identifier, state: &CompanionState) -> Result<Vec<ForwardedCopy>, SubscriptionForwardingError> {
        let withdrawn = self.withdrawals.withdraw_every_copy(local).await?;
        if let Some(companion) = &state.id {
            self.delete_companion(companion).await?;
        }
        if let Some(debt) = state.debt {
            self.redirects.companion_updated(local, debt).await?;
        }
        Ok(withdrawn)
    }

    /// Tear down what a deleted `local` left standing (clause 5.8.5.4): the route
    /// of its companion, whose row went with it, then the copies its deletion
    /// owed theirs.
    pub(crate) async fn tear_down(&self, local: &Identifier, teardown: &SubscriptionTeardown) {
        if let Some(companion) = &teardown.companion
            && let Err(error) = self.delete_companion(companion).await
        {
            warn!(subscription = %local, %companion, %error, "companion subscription could not be deleted");
        }
        self.delete_at_sources(&teardown.forwarded).await;
    }

    /// Delete each of the withdrawn `copies` at its source, whatever becomes of
    /// the others.
    pub(crate) async fn delete_at_sources(&self, copies: &[ForwardedCopy]) {
        let deletions: Vec<_> = copies
            .iter()
            .map(|copy| self.delete_owed(copy, CopySender::Step).map(move |outcome| (copy, outcome)).boxed())
            .collect();
        stream::iter(deletions)
            .buffer_unordered(self.federation.forwarding_concurrency().get())
            .for_each(|(copy, outcome)| {
                if let Err(error) = outcome {
                    warn!(registration = %copy.registration, remote = %copy.remote_subscription, %error, "a withdrawn subscription copy could not be deleted; its deletion stays owed");
                }
                ready(())
            })
            .await;
    }

    /// Delete the withdrawn `copy` at its registration's source. A registration
    /// that was removed leaves no source to ask, and its removal asked for the
    /// deletion of every copy held there. One that has expired is not removed yet,
    /// so its copy stays owed the deletion its removal asks for.
    ///
    /// # Errors
    ///
    /// Propagates the registration-store, ledger and router failures.
    pub(crate) async fn delete_owed(&self, copy: &ForwardedCopy, sender: CopySender) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let Some(registration) = self.stored_registration(&copy.registration).await? else {
            debug!(registration = %copy.registration, "registration of a withdrawn copy is gone");
            match self.withdrawals.forget_orphan(&copy.remote_subscription).await? {
                CopyAbsence::Final => self.forget_route(&copy.remote_subscription).await?,
                CopyAbsence::Open => self.withdrawals.postpone_withdrawal(&copy.remote_subscription).await?,
            }
            return Ok(SourceVerdict::Ruled);
        };
        // Read after the registration: once it names another source, nothing is owed
        // under an identifier the one before assigned.
        match IdentifierOrigin::of(&copy.remote_subscription) {
            IdentifierOrigin::Minted => {}
            IdentifierOrigin::Assigned => match self.withdrawals.standing_of_withdrawal(copy).await? {
                WithdrawalStanding::Owed => {}
                WithdrawalStanding::Settled => return Ok(SourceVerdict::Ruled),
            },
        }
        self.delete_withdrawn(&registration, &copy.remote_subscription, sender).await
    }

    /// Delete the withdrawn copy `remote` at `registration`'s source and, once
    /// the source holds none, forget it.
    ///
    /// # Errors
    ///
    /// Propagates the ledger and router failures.
    pub(crate) async fn delete_withdrawn(
        &self,
        registration: &ContextSourceRegistration,
        remote: &Identifier,
        sender: CopySender,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let forwarded = self
            .federation
            .forward_subscription(registration, SubscriptionForward::Delete { remote_id: remote }, sender.deadline())
            .await;
        let Some(failure) = forwarded.failure() else {
            self.forget_withdrawn(remote).await?;
            return Ok(SourceVerdict::Ruled);
        };
        match withdrawal_fate(&failure) {
            WithdrawalFate::Absent => {
                debug!(registration = %registration.id, %remote, %failure, "the source holds no reduced subscription copy to delete");
                self.forget_absent(remote).await?;
                Ok(SourceVerdict::Ruled)
            }
            WithdrawalFate::Unasked => {
                debug!(registration = %registration.id, %remote, %failure, "the source is asked for no deletion of a subscription");
                self.forget_unless_left(remote).await?;
                Ok(SourceVerdict::Ruled)
            }
            WithdrawalFate::Refused => {
                warn!(registration = %registration.id, %remote, %failure, "the source deletes no subscription; it keeps the reduced copy until its registration changes");
                self.forget_route(remote).await?;
                self.withdrawals.suspend_withdrawal(remote).await?;
                Ok(SourceVerdict::Ruled)
            }
            WithdrawalFate::Open => {
                warn!(registration = %registration.id, %remote, %failure, "reduced subscription copy could not be deleted at the source; it is deleted later");
                self.withdrawals.postpone_withdrawal(remote).await?;
                Ok(SourceVerdict::Withheld)
            }
        }
    }

    /// Forget the withdrawn copy `remote`, which its source answered it does not
    /// hold, unless a request may still bring it there: the source is then asked
    /// again.
    ///
    /// # Errors
    ///
    /// Propagates the ledger and router failures.
    pub(crate) async fn forget_absent(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        match self.withdrawals.await_arrival(remote).await? {
            CopyAbsence::Final => self.forget_unless_left(remote).await,
            CopyAbsence::Open => Ok(()),
        }
    }

    /// Forget the withdrawn copy `remote`, which the source just asked does not
    /// hold or is not asked to delete, unless a run holds it for another source.
    /// The run hands it on when it ends.
    ///
    /// # Errors
    ///
    /// Propagates the ledger and router failures.
    pub(crate) async fn forget_unless_left(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        if self.left_copies.is_held(remote) {
            return Ok(());
        }
        self.forget_withdrawn(remote).await
    }

    /// Forget the withdrawn copy `remote` and its route. The route goes first,
    /// so a cut-off between the two leaves the copy owed and the route found
    /// again.
    pub(crate) async fn forget_withdrawn(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        self.forget_route(remote).await?;
        self.withdrawals.withdrawn(remote).await
    }

    /// Forget the route of the withdrawn copy `remote`. An identifier a source
    /// assigned may have come to name a copy at another source since, whose route it
    /// is then.
    ///
    /// # Errors
    ///
    /// Propagates the mapping-store and router failures.
    pub(crate) async fn forget_route(&self, remote: &Identifier) -> Result<(), SubscriptionForwardingError> {
        match IdentifierOrigin::of(remote) {
            IdentifierOrigin::Minted => {}
            IdentifierOrigin::Assigned => {
                if self.mappings.notifying_copy(remote).await?.is_some() {
                    return Ok(());
                }
            }
        }
        self.router.unregister(remote).await
    }

    /// Delete the companion `companion`, which removes its mapping with it, and
    /// its route. One the store does not hold has only its route left.
    async fn delete_companion(&self, companion: &Identifier) -> Result<(), SubscriptionForwardingError> {
        match self.csource_subscriptions.delete(&self.live_target, companion).await {
            Ok(()) | Err(SubscriptionError::NotFound { .. }) => self.router.unregister(companion).await,
            Err(error) => Err(error.into()),
        }
    }

    /// Whether `registration` advertises both the creation and the deletion of
    /// subscriptions, so that a copy at its source can be replaced.
    pub(crate) fn takes_replacements(registration: &ContextSourceRegistration) -> SubscriptionForwardAdmission {
        match (
            SubscriptionForwardAdmission::of_creation(registration),
            SubscriptionForwardAdmission::of_deletion(registration),
        ) {
            (SubscriptionForwardAdmission::Forwarded, SubscriptionForwardAdmission::Forwarded) => SubscriptionForwardAdmission::Forwarded,
            (SubscriptionForwardAdmission::NotAdvertised, _) | (_, SubscriptionForwardAdmission::NotAdvertised) => SubscriptionForwardAdmission::NotAdvertised,
        }
    }
}
