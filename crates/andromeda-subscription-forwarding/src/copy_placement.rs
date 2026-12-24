//! Placing one reduced copy at a context source (clause 5.8.1.4): claimed
//! before it is sent, then settled, released or left claimed by what the source
//! answered.

use crate::{
    carried_filters::CarriedFilters,
    copy_members::given_members,
    copy_sender::CopySender,
    copy_step::CopySituation,
    error::SubscriptionForwardingError,
    forwarded_claim::{ForwardedClaim, HeldCopy, OpenClaim, PlacementRecord, SettledPlacement},
    mapping::RecordedCopy,
    minted_subscription_id::mint_subscription_id,
    redirect_ledger::{OwedTarget, RedirectTarget},
    reduced_copy::ReducedSubscription,
    service::SubscriptionForwardingService,
    source_verdict::SourceVerdict,
    update_retry::REFUSAL_PATIENCE,
    withdrawal_ledger::CopyArrival,
};
use andromeda_federation::{
    answer_verdict::AnswerVerdict,
    remote_effect::RemoteEffect,
    subscription::{SubscriptionForward, SubscriptionForwardAdmission},
    subscription_forward_failure::SubscriptionForwardFailure,
};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::registration::ContextSourceRegistration;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use chrono::{DateTime, Utc};
use http::StatusCode;
use std::time::Duration;
use tracing::{debug, warn};

/// Which copy a claim is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaimedCopy {
    /// The recorded one, which its source has not accepted yet.
    First,
    /// One that takes the place of the recorded one.
    Replacement,
}

/// What a failed forward does to the claim it was sent for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClaimFate {
    /// The source holds the copy, so the claim settles.
    Settle,
    /// The source takes nothing as sent, so the claim ends. What it may hold
    /// under the identifier from an earlier send is to be deleted.
    Release,
    /// The source may hold the copy, or may take it another time, so the claim
    /// stands and the copy is sent again.
    Stand,
    /// The source refused the request for a reason that can pass, so the claim
    /// stands for [`REFUSAL_PATIENCE`].
    StandRefused,
}

/// Whether the refusal of status `status` can pass without a change of what was
/// sent: credentials that ran out are renewed (401, 403), and a gateway answers
/// 404 while the source behind it is started again.
fn can_pass(status: u16) -> bool {
    [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN, StatusCode::NOT_FOUND]
        .iter()
        .any(|passing| passing.as_u16() == status)
}

/// Whether a refusal that began at `since` has lasted longer than it is waited
/// for.
fn patience_ran_out(since: Option<DateTime<Utc>>) -> bool {
    since.is_some_and(|since| {
        Utc::now()
            .signed_duration_since(since)
            .to_std()
            .is_ok_and(|refused| refused >= REFUSAL_PATIENCE)
    })
}

/// What `failure` does to the claim of a copy whose source has refused it since
/// `refused_since`, `claimed` saying which copy that is.
///
/// A source that refuses the copy as sent refuses the next one too. It may hold
/// the copy all the same, since credentials that ran out are refused before the
/// source looks for it. A refusal that can pass is no verdict on a first copy,
/// which nothing but its claim has sent again. A replacement is sent again for
/// the update the recorded copy is still owed.
///
/// A registration that loops back into this broker or does not advertise the
/// creation was sent nothing. An answer that depends on the moment it came, no
/// answer, and a forward that never reached the source all leave open what a
/// later send finds, and a source that is down when a subscription is created is
/// so given its copy once it is back.
fn claim_fate(failure: &SubscriptionForwardFailure, claimed: ClaimedCopy, refused_since: Option<DateTime<Utc>>) -> ClaimFate {
    match failure.remote_effect() {
        RemoteEffect::Present => ClaimFate::Settle,
        RemoteEffect::Possible => ClaimFate::Stand,
        RemoteEffect::Untouched => match failure {
            SubscriptionForwardFailure::Answered(answer) => match answer.verdict() {
                AnswerVerdict::Refused if claimed == ClaimedCopy::First && can_pass(answer.status) && !patience_ran_out(refused_since) => {
                    ClaimFate::StandRefused
                }
                AnswerVerdict::Refused => ClaimFate::Release,
                AnswerVerdict::Withheld => ClaimFate::Stand,
            },
            SubscriptionForwardFailure::Transport(_) => ClaimFate::Stand,
            SubscriptionForwardFailure::LoopDetected | SubscriptionForwardFailure::NotAdvertised => ClaimFate::Release,
        },
    }
}

impl SubscriptionForwardingService {
    /// Record a copy of `local` at `registration` under an identifier minted
    /// for it and a claim of `lease`, before anything is sent.
    ///
    /// # Errors
    ///
    /// Propagates the failure to mint the identifier and the mapping-store
    /// failure.
    pub(crate) async fn claim_copy(
        &self,
        local: &Identifier,
        registration: &Identifier,
        lease: Duration,
    ) -> Result<ForwardedClaim, SubscriptionForwardingError> {
        self.mappings.claim_forwarded(local, registration, &mint_subscription_id()?, lease).await
    }

    /// Send the copy `claim` stands for, written from the subscription and the
    /// registration as they stand in `at`.
    ///
    /// A registration that has stopped advertising the creation of subscriptions
    /// takes no copy (clause 5.8.1.4), so what an earlier send may have left at
    /// its source is withdrawn.
    ///
    /// # Errors
    ///
    /// As [`SubscriptionForwardingService::send_claimed`].
    pub(crate) async fn resend(&self, at: &CopySituation<'_>, copy: &RecordedCopy, claim: &OpenClaim) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let CopySituation {
            subscription,
            registration,
            sender,
            ..
        } = at;
        match (SubscriptionForwardAdmission::of_creation(registration), claim) {
            (SubscriptionForwardAdmission::Forwarded, OpenClaim::Recorded) => self.send_claimed(at, copy, &copy.remote).await,
            (SubscriptionForwardAdmission::Forwarded, OpenClaim::Replacement(replacement)) => self.send_claimed(at, copy, replacement).await,
            (SubscriptionForwardAdmission::NotAdvertised, OpenClaim::Recorded) => self.withdraw_copy(&subscription.id, registration, *sender).await,
            (SubscriptionForwardAdmission::NotAdvertised, OpenClaim::Replacement(replacement)) => self.end_claim(at, replacement).await,
        }
    }

    /// Send the copy claimed as `claimed` to the source of the registration of
    /// `at`, `copy` being the one recorded there: the claimed one itself, or the
    /// one it takes the place of.
    ///
    /// The identifier is routed before the copy is sent, so a notification the
    /// source sends under it the moment it holds it finds its record and its
    /// route. An answer saying the source holds the copy settles the claim,
    /// under an identifier the source assigned when it assigned one.
    ///
    /// # Errors
    ///
    /// Propagates the mapping-store and router failures, and the failure to
    /// process the subscription's `@context` and to reduce the subscription.
    pub(crate) async fn send_claimed(
        &self,
        at: &CopySituation<'_>,
        copy: &RecordedCopy,
        claimed: &Identifier,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let CopySituation {
            subscription,
            came_through,
            registration,
            sender,
            ..
        } = at;
        let form = self.copy_form(subscription);
        let names = self.names_of(&form.context).await?;
        let filters = CarriedFilters::at(registration, subscription, form.carriage)?;
        self.router.register(claimed, &self.tenant).await?;
        // Boxed, since the copy is held across the forward and the request is a wide value.
        let body = Box::new(
            ReducedSubscription::reduce(subscription, registration, &self.receiver, claimed, filters, &names)
                .await?
                .request,
        );
        let forwarded = self
            .federation
            .forward_subscription(
                registration,
                SubscriptionForward::Create {
                    body: &body,
                    context: &form.context,
                    via: *came_through,
                },
                sender.deadline(),
            )
            .await;
        let settled = |assigned, held| SettledPlacement {
            claimed: claimed.clone(), // clone: the settlement names the claim beside the identifier the source assigned
            assigned,
            held,
        };
        let Some(failure) = forwarded.failure() else {
            let held = HeldCopy::AsSent {
                members: given_members(&body),
                settles: copy.debt,
            };
            return self.settle_placement(at, copy, settled(forwarded.assigned_id(claimed), held)).await;
        };
        let which = if *claimed == copy.remote {
            ClaimedCopy::First
        } else {
            ClaimedCopy::Replacement
        };
        match claim_fate(&failure, which, copy.refused_since) {
            ClaimFate::Settle => {
                debug!(subscription = %subscription.id, registration = %registration.id, %failure, "the source already holds the reduced subscription copy");
                self.settle_placement(at, copy, settled(claimed.clone(), HeldCopy::EarlierSend)).await
            }
            ClaimFate::Release => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "reduced subscription copy was not accepted by the source");
                let verdict = self.end_claim(at, claimed).await?;
                self.postpone_copy(&subscription.id, registration).await?;
                Ok(verdict)
            }
            ClaimFate::Stand => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "reduced subscription copy got no verdict from the source and stays claimed; it is sent again later");
                let owed = self.postpone_copy(&subscription.id, registration).await?;
                self.keep_track(&subscription.id, registration, claimed, owed).await?;
                Ok(SourceVerdict::Withheld)
            }
            ClaimFate::StandRefused => {
                warn!(subscription = %subscription.id, registration = %registration.id, %failure, "the source refused its reduced subscription copy for a reason that can pass; it is sent again later");
                let owed = self.redirects.postpone_refused(&subscription.id, &registration.id).await?;
                self.keep_track(&subscription.id, registration, claimed, owed).await?;
                Ok(SourceVerdict::Withheld)
            }
        }
    }

    /// Owe the deletion of the copy `claimed`, which was sent to `registration`'s
    /// source and may still arrive there, when `owed` says that nothing is owed
    /// `local` there any more and the copy is recorded no more either. It was
    /// withdrawn while it was sent, and its deletion may have come first. A copy a
    /// notification settled meanwhile owes nothing and is recorded.
    async fn keep_track(
        &self,
        local: &Identifier,
        registration: &ContextSourceRegistration,
        claimed: &Identifier,
        owed: OwedTarget,
    ) -> Result<(), SubscriptionForwardingError> {
        match owed {
            OwedTarget::Something => Ok(()),
            OwedTarget::Nothing => {
                let recorded = self.mappings.copy_at(local, &registration.id).await?;
                if recorded.is_some_and(|copy| copy.remote == *claimed) {
                    return Ok(());
                }
                self.withdrawals
                    .owe_withdrawal(&unrecorded(registration, claimed), CopyArrival::OpenFor(self.placement_lease))
                    .await
            }
        }
    }

    /// End the claim of `claimed` for the copy of `at`, which its source refused
    /// or is not to be sent, and delete what the source may hold under it. A claim
    /// a notification of the copy settled meanwhile is left alone.
    async fn end_claim(&self, at: &CopySituation<'_>, claimed: &Identifier) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let CopySituation {
            subscription,
            registration,
            sender,
            ..
        } = at;
        match self.withdrawals.withdraw_claimed(&subscription.id, &registration.id, claimed).await? {
            Some(copy) => self.delete_withdrawn(registration, &copy.remote_subscription, *sender).await,
            None => Ok(SourceVerdict::Ruled),
        }
    }

    /// Space the next attempt at the copy of `local` at `registration`.
    ///
    /// # Errors
    ///
    /// Propagates the redirect ledger's failure.
    pub(crate) async fn postpone_copy(&self, local: &Identifier, registration: &ContextSourceRegistration) -> Result<OwedTarget, SubscriptionForwardingError> {
        let copy = RedirectTarget::CopyAt(registration.id.clone()); // clone: the ledger names a copy by an owned target
        self.redirects.postpone(local, &copy).await
    }

    /// Settle the placement the source of `at` accepted, and delete the copy it
    /// replaced there.
    ///
    /// A source that assigned another identifier notifies under that one (clause
    /// 5.2.12), so it is routed as well. A source that accepted a copy nothing
    /// records any more is asked to delete it.
    async fn settle_placement(
        &self,
        at: &CopySituation<'_>,
        copy: &RecordedCopy,
        settled: SettledPlacement,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let CopySituation {
            subscription,
            registration,
            sender,
            ..
        } = at;
        let SettledPlacement { claimed, assigned, .. } = &settled;
        if assigned != claimed {
            self.router.register(assigned, &self.tenant).await?;
        }
        let record = self.mappings.settle_forwarded(&subscription.id, &registration.id, &settled).await?;
        if assigned != claimed {
            self.router.unregister(claimed).await?;
        }
        match record {
            PlacementRecord::Settled if *claimed == copy.remote => Ok(SourceVerdict::Ruled),
            PlacementRecord::Settled => self.delete_withdrawn(registration, &copy.remote, *sender).await,
            PlacementRecord::Gone => {
                debug!(subscription = %subscription.id, registration = %registration.id, "a reduced subscription copy was accepted after its record was removed; it is deleted again");
                self.withdraw_unrecorded(registration, assigned, *sender).await
            }
        }
    }

    /// Delete the copy `remote`, which no mapping names, at `registration`'s
    /// source.
    async fn withdraw_unrecorded(
        &self,
        registration: &ContextSourceRegistration,
        remote: &Identifier,
        sender: CopySender,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        self.withdrawals.owe_withdrawal(&unrecorded(registration, remote), CopyArrival::Settled).await?;
        self.delete_withdrawn(registration, remote, sender).await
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
