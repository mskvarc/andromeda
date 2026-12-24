//! What becomes of a copy a step sent to a context source and that nothing records
//! once the send has ended (clauses 5.8.1.4, 5.8.5.4, 5.9.3 and 5.9.4).
//!
//! A copy leaves the mappings while the request that places it is on its way when
//! its subscription is deleted, or when its registration comes to name another
//! source or is removed. Whoever changed that asks the source for the deletion at
//! once. A source that has not stored the copy by then answers that it holds none
//! and can store it afterwards. So the step that sent the copy owes the deletion
//! once more after the send.
//!
//! While the registration names that source, it is asked as for any other withdrawn
//! copy. Once it names another one or is gone, the step is the last to know where
//! the copy was sent. It then has that source asked as often as one a registration
//! stopped naming is asked for the copies left there, and what that source does not
//! confirm goes the way of those.

use crate::{
    copy_sender::CopySender,
    copy_step::CopySituation,
    error::SubscriptionForwardingError,
    left_copies::{LateArrival, LeftCopy},
    registration_change::CopyRelevance,
    service::SubscriptionForwardingService,
    source_verdict::SourceVerdict,
    withdrawal_ledger::CopyArrival,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use std::sync::Arc;

/// Whether the registration a copy was sent by still leads to the source it was
/// sent to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceSentTo {
    /// It names that source.
    Named,
    /// It names another one, or it is gone.
    Left,
}

impl SubscriptionForwardingService {
    /// Owe the deletion of the copy `claimed`, which was sent to the source of `at`
    /// and may still arrive there, unless the record or its claim names it. What else
    /// is recorded or claimed there says nothing of it: a registration that came to
    /// name another source has a copy of its own for that one.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read the copy and the registration, and to owe the
    /// deletion.
    pub(crate) async fn keep_track(self: &Arc<Self>, at: &CopySituation<'_>, claimed: &Identifier) -> Result<(), SubscriptionForwardingError> {
        let CopySituation {
            subscription, registration, ..
        } = at;
        let recorded = self.mappings.copy_at(&subscription.id, &registration.id).await?;
        if recorded.is_some_and(|copy| copy.is_named(claimed)) {
            return Ok(());
        }
        let copy = self.left_copies.take(claimed.clone(), LateArrival::Possible); // clone: the attempts outlive the step
        self.withdrawals
            .owe_withdrawal(&unrecorded(registration, claimed), CopyArrival::OpenFor(self.placement_lease))
            .await?;
        // Read once the deletion is owed: whoever has the registration name another
        // source after that finds the copy among those left at this one.
        match self.source_sent_to(registration).await? {
            SourceSentTo::Named => {}
            SourceSentTo::Left => self.ask_about_sent(registration, copy),
        }
        Ok(())
    }

    /// Delete the copy `remote`, which the source of `registration` accepted and no
    /// mapping names.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read the registration, and the ledger and router
    /// failures.
    pub(crate) async fn withdraw_unrecorded(
        self: &Arc<Self>,
        registration: &ContextSourceRegistration,
        remote: &Identifier,
        sender: CopySender,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let owed = unrecorded(registration, remote);
        let copy = self.left_copies.take(remote.clone(), LateArrival::AsRecorded); // clone: the attempts outlive the step
        let sent_to = match &copy {
            LeftCopy::Owed(_) => {
                self.withdrawals.owe_withdrawal(&owed, CopyArrival::Settled).await?;
                self.source_sent_to(registration).await?
            }
            // Another source may hold a subscription of its own under the identifier,
            // so nothing is owed before the registration is known to name this one.
            LeftCopy::Unowed(_) => {
                let sent_to = self.source_sent_to(registration).await?;
                if sent_to == SourceSentTo::Named {
                    self.withdrawals.owe_withdrawal(&owed, CopyArrival::Settled).await?;
                }
                sent_to
            }
        };
        match sent_to {
            SourceSentTo::Named => {
                // The answer of the source is the last word on a copy nobody holds.
                drop(copy);
                self.delete_withdrawn(registration, remote, sender).await
            }
            SourceSentTo::Left => {
                self.ask_about_sent(registration, copy);
                Ok(SourceVerdict::Ruled)
            }
        }
    }

    /// Whether the registration stored under the identifier of `sent` names the
    /// source `sent` does.
    async fn source_sent_to(&self, sent: &ContextSourceRegistration) -> Result<SourceSentTo, SubscriptionForwardingError> {
        let standing = self.stored_registration(&sent.id).await?;
        Ok(match standing.map(|standing| CopyRelevance::of_update(sent, &standing)) {
            Some(CopyRelevance::Relevant | CopyRelevance::Irrelevant) => SourceSentTo::Named,
            Some(CopyRelevance::Moved) | None => SourceSentTo::Left,
        })
    }
}

/// The copy `remote` at `registration`, which no mapping names, for the ledger of
/// the withdrawn ones.
fn unrecorded(registration: &ContextSourceRegistration, remote: &Identifier) -> ForwardedCopy {
    ForwardedCopy {
        registration: registration.id.clone(), // clone: a copy owns the registration it names
        remote_subscription: remote.clone(),
    }
}
