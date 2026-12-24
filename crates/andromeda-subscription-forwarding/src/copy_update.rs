//! Updating the reduced copy a context source holds (clause 5.8.1.4,
//! "updated"), and what follows from what the source made of the update.
//!
//! The source decides the filters its copy carries (clause 5.8.6), so a copy
//! that missed an update of the local subscription notifies by filters the
//! subscriber replaced. The update is owed from the transaction that made it
//! until the source has taken it, and a source that gave no verdict is sent it
//! again as [`UPDATE_RETRY`](crate::update_retry::UPDATE_RETRY) spaces the
//! attempts.
//!
//! A copy whose source never takes the update is replaced. The replacement is
//! placed beside it, and the copy is deleted once the source has accepted the
//! replacement, so a source that refuses it, or is not reached, goes on
//! notifying under the copy it has, and this broker decides the filters of the
//! subscription on what it notifies. A source that cannot delete a copy is
//! given no further one, or every update would leave another there.

use crate::{
    carried_filters::CarriedFilters,
    copy_members::{given_members, members_after},
    copy_step::CopySituation,
    error::SubscriptionForwardingError,
    forwarded_claim::ForwardedClaim,
    mapping::RecordedCopy,
    minted_subscription_id::mint_subscription_id,
    redirect_ledger::DebtKey,
    reduced_copy::ReducedSubscription,
    service::SubscriptionForwardingService,
    source_verdict::SourceVerdict,
    withdrawal_ledger::SourceDeletions,
};
use andromeda_federation::{
    answer_verdict::AnswerVerdict,
    subscription::{ForwardedSubscription, SubscriptionForward, SubscriptionForwardAdmission, reads_member_deletions},
    subscription_forward_failure::SubscriptionForwardFailure,
};
use http::StatusCode;
use std::sync::Arc;
use tracing::{debug, warn};

/// What a source made of an update of the copy it holds.
#[derive(Debug)]
enum CopyUpdate {
    /// The source took the update, so the copy holds the subscription as it was
    /// read for it.
    Taken,
    /// The registration does not advertise the update of subscriptions, so
    /// nothing was sent.
    NotAdvertised,
    /// The update takes a member from the copy, the source's version reads no
    /// deletion and the copy can be replaced, so nothing was sent: the source
    /// would keep the member.
    Unreadable,
    /// The same, but the copy cannot be replaced. The source took what it reads
    /// of the update, the receiver among it, and keeps the member.
    TakenWithoutDeletions,
    /// The source holds no copy under the identifier (404, clause 5.8.2.4), so
    /// there is none to update.
    Missing,
    /// The source never takes the update as sent, because it refused it as
    /// sent or the registration loops back into this broker.
    Refused(SubscriptionForwardFailure),
    /// No verdict came back, or one that depends on the moment the update
    /// came, so the source may take it another time.
    Withheld(SubscriptionForwardFailure),
}

/// Whether the version of a source reads the deletions an update names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FragmentDeletions {
    /// It does, or the update names none.
    Read,
    /// It reads none, so they are left out of what is sent.
    Unread,
}

/// Whether the source holds the copy another is to take the place of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplacedCopy {
    /// It does, so it has to be able to delete it.
    Held,
    /// It answered that it holds none.
    Missing,
}

/// What becomes of a copy its source takes no update of and that cannot be
/// replaced either.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WithoutReplacement {
    /// Nothing is sent until the subscription or the registration changes,
    /// since what stands in the way is what the registration declares.
    Suspended,
    /// The update is sent again later, since the source may answer it otherwise
    /// then.
    Retried,
}

impl CopyUpdate {
    /// What `forwarded`, the forward of an update, says the source made of it.
    fn of(forwarded: &ForwardedSubscription) -> CopyUpdate {
        if forwarded.admission == SubscriptionForwardAdmission::NotAdvertised {
            return CopyUpdate::NotAdvertised;
        }
        let Some(failure) = forwarded.failure() else {
            return CopyUpdate::Taken;
        };
        let verdict = match &failure {
            SubscriptionForwardFailure::Answered(answer) if answer.status == StatusCode::NOT_FOUND.as_u16() => return CopyUpdate::Missing,
            SubscriptionForwardFailure::Answered(answer) => answer.verdict(),
            SubscriptionForwardFailure::Transport(_) => AnswerVerdict::Withheld,
            SubscriptionForwardFailure::LoopDetected => AnswerVerdict::Refused,
            SubscriptionForwardFailure::NotAdvertised => return CopyUpdate::NotAdvertised,
        };
        match verdict {
            AnswerVerdict::Refused => CopyUpdate::Refused(failure),
            AnswerVerdict::Withheld => CopyUpdate::Withheld(failure),
        }
    }
}

impl SubscriptionForwardingService {
    /// Bring `copy`, which owes `debt`, to the subscription as it stands in `at`.
    ///
    /// # Errors
    ///
    /// Propagates the failure to process the subscription's `@context`, to
    /// reduce the subscription and to read or write the ledgers, the mappings
    /// and the routes.
    pub(crate) async fn update_copy(
        self: &Arc<Self>,
        at: &CopySituation<'_>,
        copy: &RecordedCopy,
        debt: DebtKey,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let CopySituation {
            subscription, registration, ..
        } = at;
        match self.send_update(at, copy, debt).await? {
            CopyUpdate::Taken => Ok(SourceVerdict::Ruled),
            CopyUpdate::NotAdvertised => {
                debug!(subscription = %subscription.id, registration = %registration.id, "registration does not advertise updateSubscription; the copy is replaced");
                self.replace_copy(at, copy, debt, ReplacedCopy::Held, WithoutReplacement::Suspended).await
            }
            CopyUpdate::TakenWithoutDeletions => {
                debug!(subscription = %subscription.id, registration = %registration.id, "the version of the source reads no deletion of a member and the copy cannot be replaced; the copy stays outdated");
                self.redirects.suspend(&subscription.id, &registration.id, debt).await?;
                Ok(SourceVerdict::Ruled)
            }
            CopyUpdate::Unreadable => {
                debug!(subscription = %subscription.id, registration = %registration.id, "the version of the source reads no deletion of a member; the copy is replaced");
                self.replace_copy(at, copy, debt, ReplacedCopy::Held, WithoutReplacement::Suspended).await
            }
            CopyUpdate::Missing => {
                warn!(subscription = %subscription.id, registration = %registration.id, "the source holds no reduced subscription copy to update; another one is placed");
                self.replace_copy(at, copy, debt, ReplacedCopy::Missing, WithoutReplacement::Suspended).await
            }
            CopyUpdate::Refused(failure) => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "the source refused the update of its reduced subscription copy; the copy is replaced");
                self.replace_copy(at, copy, debt, ReplacedCopy::Held, WithoutReplacement::Retried).await
            }
            CopyUpdate::Withheld(failure) => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "the update of a reduced subscription copy got no verdict from the source; it is sent again later");
                self.postpone_copy(at, copy).await?;
                Ok(SourceVerdict::Withheld)
            }
        }
    }

    /// Send the source the update of `copy` to the subscription as it stands in
    /// `at`, each member the source may hold and the subscription does not give
    /// the copy as a deletion.
    ///
    /// The update may reach the source and its answer not reach this broker, so
    /// the members it sets are recorded as held before it is sent. A copy whose
    /// source took it is relieved of `debt`.
    async fn send_update(&self, at: &CopySituation<'_>, copy: &RecordedCopy, debt: DebtKey) -> Result<CopyUpdate, SubscriptionForwardingError> {
        let CopySituation {
            subscription,
            came_through,
            registration,
            sender,
            ..
        } = at;
        if SubscriptionForwardAdmission::of_update(registration) == SubscriptionForwardAdmission::NotAdvertised {
            return Ok(CopyUpdate::NotAdvertised);
        }
        let form = self.copy_form(subscription);
        let names = self.names_of(&form.context).await?;
        let filters = CarriedFilters::at(registration, subscription, form.carriage)?;
        // Boxed: the fragment is held across the forward, and the request is a wide value.
        let fragment = Box::new(
            ReducedSubscription::reduce(subscription, registration, &self.receiver, &copy.remote, filters, &names)
                .await?
                .as_fragment(copy.held),
        );
        let deletions = if fragment.ngsi_ld_null_member().is_none() || reads_member_deletions(registration)? {
            FragmentDeletions::Read
        } else {
            FragmentDeletions::Unread
        };
        if deletions == FragmentDeletions::Unread && SubscriptionForwardingService::takes_replacements(registration) == SubscriptionForwardAdmission::Forwarded
        {
            return Ok(CopyUpdate::Unreadable);
        }
        let given = given_members(&fragment);
        if !given.is_subset(copy.held) {
            self.redirects.record_held(&subscription.id, &registration.id, copy.held | given).await?;
        }
        let forwarded = self
            .federation
            .forward_subscription(
                registration,
                SubscriptionForward::Update {
                    remote_id: &copy.remote,
                    body: &fragment,
                    context: &form.context,
                    via: *came_through,
                },
                sender.deadline(),
            )
            .await;
        match (CopyUpdate::of(&forwarded), deletions) {
            (CopyUpdate::Taken, FragmentDeletions::Read) => {
                self.redirects
                    .copy_updated(&subscription.id, &registration.id, debt, members_after(copy.held, &fragment))
                    .await?;
                Ok(CopyUpdate::Taken)
            }
            (CopyUpdate::Taken, FragmentDeletions::Unread) => Ok(CopyUpdate::TakenWithoutDeletions),
            (
                untaken @ (CopyUpdate::NotAdvertised
                | CopyUpdate::Unreadable
                | CopyUpdate::TakenWithoutDeletions
                | CopyUpdate::Missing
                | CopyUpdate::Refused(_)
                | CopyUpdate::Withheld(_)),
                FragmentDeletions::Read | FragmentDeletions::Unread,
            ) => Ok(untaken),
        }
    }

    /// Place a copy of the subscription as it stands in `at` in place of `copy`,
    /// which owes `debt` and goes on being the recorded one until the source has
    /// accepted the other.
    ///
    /// A source that holds the copy, as `replaced` says, is given no further one
    /// where it cannot delete it: when the registration does not advertise it,
    /// and while the source has yet to delete one it was asked to. The copy then
    /// stays owed the update, and `otherwise` says when the next attempt is.
    async fn replace_copy(
        self: &Arc<Self>,
        at: &CopySituation<'_>,
        copy: &RecordedCopy,
        debt: DebtKey,
        replaced: ReplacedCopy,
        otherwise: WithoutReplacement,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let CopySituation {
            subscription, registration, ..
        } = at;
        let admission = match replaced {
            ReplacedCopy::Held => SubscriptionForwardingService::takes_replacements(registration),
            ReplacedCopy::Missing => SubscriptionForwardAdmission::of_creation(registration),
        };
        if admission == SubscriptionForwardAdmission::NotAdvertised {
            debug!(subscription = %subscription.id, registration = %registration.id, "registration does not advertise what replacing a copy takes; the copy stays outdated");
            match otherwise {
                WithoutReplacement::Suspended => self.redirects.suspend(&subscription.id, &registration.id, debt).await?,
                WithoutReplacement::Retried => {
                    self.postpone_copy(at, copy).await?;
                }
            }
            return Ok(SourceVerdict::Ruled);
        }
        if replaced == ReplacedCopy::Held && self.withdrawals.deletions_at(&registration.id).await? == SourceDeletions::Outstanding {
            debug!(subscription = %subscription.id, registration = %registration.id, "the source has yet to delete a copy; it is given no further one");
            self.postpone_copy(at, copy).await?;
            return Ok(SourceVerdict::Ruled);
        }
        let replacement = mint_subscription_id()?;
        match self
            .mappings
            .claim_replacement(&subscription.id, &registration.id, &replacement, debt, self.placement_lease)
            .await?
        {
            ForwardedClaim::Claimed => self.send_claimed(at, copy, &replacement).await,
            ForwardedClaim::Declined => Ok(SourceVerdict::Ruled),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::copy_update::CopyUpdate;
    use andromeda_federation::{
        answer_body::AnswerBody,
        outcome::ForwardedWriteOutcome,
        subscription::{ForwardedSubscription, SubscriptionForwardAdmission},
    };

    fn forwarded(outcome: ForwardedWriteOutcome) -> ForwardedSubscription {
        ForwardedSubscription {
            admission: SubscriptionForwardAdmission::Forwarded,
            outcome: Some(outcome),
        }
    }

    fn answered(status: u16) -> ForwardedSubscription {
        forwarded(ForwardedWriteOutcome::RemoteHttpFailure {
            status,
            body: AnswerBody::Absent,
        })
    }

    #[test]
    fn a_completed_update_is_taken() {
        let completed = forwarded(ForwardedWriteOutcome::Completed {
            status: 204,
            body: AnswerBody::Absent,
        });
        assert!(matches!(CopyUpdate::of(&completed), CopyUpdate::Taken));
    }

    #[test]
    fn an_update_never_sent_is_not_advertised() {
        let unsent = ForwardedSubscription {
            admission: SubscriptionForwardAdmission::NotAdvertised,
            outcome: None,
        };
        assert!(matches!(CopyUpdate::of(&unsent), CopyUpdate::NotAdvertised));
    }

    #[test]
    fn an_update_of_a_copy_the_source_does_not_hold_finds_it_missing() {
        assert!(matches!(CopyUpdate::of(&answered(404)), CopyUpdate::Missing));
    }

    #[test]
    fn an_update_the_source_refused_as_sent_is_refused() {
        assert!(matches!(CopyUpdate::of(&answered(400)), CopyUpdate::Refused(_)));
        assert!(matches!(
            CopyUpdate::of(&forwarded(ForwardedWriteOutcome::LoopDetected)),
            CopyUpdate::Refused(_)
        ));
    }

    #[test]
    fn an_update_answered_by_the_moment_it_came_is_withheld() {
        for status in [429, 500, 503, 504] {
            assert!(matches!(CopyUpdate::of(&answered(status)), CopyUpdate::Withheld(_)), "{status}");
        }
    }
}
