//! What one step does about the copy of a local subscription at one
//! registration's context source (clauses 5.8.1.4 and 5.8.2.4).
//!
//! A step is not told what changed. It reads the record of the copy, then the
//! subscription and the registration, and brings the source from the one to the
//! others, whichever of an update of the subscription, a change of the
//! registration, a companion notification or an overdue debt it runs for. So a
//! notification handled late, twice or beside another step leaves the source
//! where a single one would have.
//!
//! The record is read first. A change committed after that read has put another
//! debt in its place, which the step cannot clear with the key it read, so a
//! copy sent from a state older than the last change always stays owed. The rule
//! a step decides by belongs to one state of the subscription. A step that finds
//! another state leaves the copy to the change that made it, which owes the copy
//! an update of its own.
//!
//! The steps of one copy run one after the other, and those of different copies
//! beside each other, so a source that does not answer holds up its own copy
//! alone.

use crate::{
    copy_rule::{CopyDemand, CopyRule},
    copy_sender::CopySender,
    error::SubscriptionForwardingError,
    forwarded_claim::{ForwardedClaim, OpenClaim},
    mapping::{RecordedCopy, RegistrationWrite},
    participation::stays_local,
    redirect_ledger::DebtKey,
    service::SubscriptionForwardingService,
    source_verdict::SourceVerdict,
};
use andromeda_federation::subscription::SubscriptionForwardAdmission;
use andromeda_http_headers::via::Via;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{notification::CsrTriggerReason, registration::ContextSourceRegistration, subscription::Subscription};
use chrono::Utc;
use std::{sync::Arc, time::Duration};
use tracing::debug;

/// What a step does about one copy.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CopyStep<'c> {
    /// Claim a copy, which the next step sends.
    Place,
    /// Send the copy a claim stands for again.
    Resend(&'c RecordedCopy, &'c OpenClaim),
    /// Bring the recorded copy to what the subscription and the registration
    /// give it, which settles the debt named.
    Update(&'c RecordedCopy, DebtKey),
    /// Delete the copy at the source and forget it.
    Withdraw,
    /// Nothing: the source holds what it is to hold.
    Leave,
}

/// What a source that is to hold a copy as `demand` says calls for, given the
/// copy recorded there.
///
/// An open claim goes before a debt, since the copy sent for it is written from
/// the state the debt stands for.
const fn step_for(demand: CopyDemand, copy: Option<&RecordedCopy>) -> CopyStep<'_> {
    match (demand, copy) {
        (CopyDemand::Wanted, None) => CopyStep::Place,
        (CopyDemand::Wanted | CopyDemand::Retained | CopyDemand::WantedIfReconsidered, Some(copy)) => match (&copy.claim, copy.debt) {
            (Some(claim), _) => CopyStep::Resend(copy, claim),
            (None, Some(debt)) => CopyStep::Update(copy, debt),
            (None, None) => CopyStep::Leave,
        },
        (CopyDemand::Unwanted, Some(_)) => CopyStep::Withdraw,
        (CopyDemand::Unwanted | CopyDemand::Retained | CopyDemand::WantedIfReconsidered, None) => CopyStep::Leave,
    }
}

/// The copy of a local subscription at one registration, read in the order a
/// step relies on.
pub(crate) struct CopySituation<'r> {
    /// The record of the copy, `None` when the source is recorded to hold none.
    copy: Option<RecordedCopy>,
    /// The local subscription.
    pub(crate) subscription: Subscription,
    /// The `Via` chain the subscription came here with, which the copy is sent
    /// with.
    pub(crate) came_through: Option<&'r Via>,
    /// The registration.
    pub(crate) registration: ContextSourceRegistration,
    /// Whether its source is to hold a copy.
    demand: CopyDemand,
    /// Who brings the source to it.
    pub(crate) sender: CopySender,
}

impl CopySituation<'_> {
    /// What the situation calls for.
    const fn step(&self) -> CopyStep<'_> {
        step_for(self.demand, self.copy.as_ref())
    }
}

/// Whether a registration a companion notification names is left with work for
/// the step it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StepNeed {
    /// A step has to bring the copy up to date.
    Needed,
    /// Nothing is to be done, or another step is doing it.
    Unneeded,
}

/// Whether the copy an update is owed to is brought up to date for a companion
/// notification that gives `reason`.
///
/// A companion that was updated is notified of every registration it matches as
/// newly matching. The change that updated it owed each copy its update, and
/// whoever made that change sends it, or the background pass does when it falls
/// due. A notification that sent it as well would send a source that just gave no
/// verdict the same update again.
const fn need_of_update(reason: Option<CsrTriggerReason>) -> StepNeed {
    match reason {
        Some(CsrTriggerReason::NewlyMatching) => StepNeed::Unneeded,
        Some(CsrTriggerReason::Updated | CsrTriggerReason::NoLongerMatching) | None => StepNeed::Needed,
    }
}

impl SubscriptionForwardingService {
    /// The copy of `local` at `registration`, `None` when either does not exist,
    /// `local` stays out of distributed operations, or `rule` belongs to another
    /// state of `local`.
    async fn situation<'r>(
        &self,
        local: &Identifier,
        registration: &Identifier,
        rule: &'r CopyRule,
        sender: CopySender,
    ) -> Result<Option<CopySituation<'r>>, SubscriptionForwardingError> {
        let copy = self.mappings.copy_at(local, registration).await?;
        let Some(stored) = self.lookup.get(&self.live_target, local).await? else {
            debug!(subscription = %local, "a copy names a subscription that no longer exists");
            return Ok(None);
        };
        if stays_local(&stored.subscription, Utc::now()) {
            debug!(subscription = %local, "a copy names a subscription out of distributed operations");
            return Ok(None);
        }
        if !rule.is_of(&stored.subscription) {
            debug!(subscription = %local, %registration, "a subscription changed under a step; the change brings the copy up to date");
            return Ok(None);
        }
        let Some(registration) = self.stored_registration(registration).await? else {
            debug!(subscription = %local, %registration, "a copy names a registration that no longer exists");
            return Ok(None);
        };
        Ok(Some(CopySituation {
            copy,
            demand: self.demand(rule, &registration).await?,
            subscription: stored.subscription,
            came_through: rule.came_through(),
            registration,
            sender,
        }))
    }

    /// Whether the source of `registration` is to hold a copy by `rule`, what
    /// became of the registration being read where the rule asks for it.
    ///
    /// # Errors
    ///
    /// Propagates the mapping store's failure.
    pub(crate) async fn demand(&self, rule: &CopyRule, registration: &ContextSourceRegistration) -> Result<CopyDemand, SubscriptionForwardingError> {
        match rule.demand(registration) {
            CopyDemand::WantedIfReconsidered => Ok(match self.mappings.last_write_of(&registration.id).await? {
                RegistrationWrite::Reconsidered => CopyDemand::Wanted,
                RegistrationWrite::Renewed => CopyDemand::Retained,
            }),
            decided @ (CopyDemand::Wanted | CopyDemand::Retained | CopyDemand::Unwanted) => Ok(decided),
        }
    }

    /// Whether the copy of `local` at `registration`, which a companion
    /// notification giving `reason` names, needs a step, a copy that is missing
    /// being claimed for it first.
    ///
    /// The claim outlives whatever becomes of the step: a claim no step settles
    /// is resumed once its lease has run out. A claim found standing belongs to
    /// the step that made it, or to that resumption.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read the copy and what it is written from, to
    /// mint an identifier and to record the claim.
    pub(crate) async fn needs_step(
        &self,
        local: &Identifier,
        registration: &Identifier,
        rule: &CopyRule,
        reason: Option<CsrTriggerReason>,
    ) -> Result<StepNeed, SubscriptionForwardingError> {
        let Some(situation) = self.situation(local, registration, rule, CopySender::Step).await? else {
            return Ok(StepNeed::Unneeded);
        };
        match situation.step() {
            CopyStep::Place => Ok(match self.claim_placement(local, &situation.registration, self.placement_lease).await? {
                ForwardedClaim::Claimed => StepNeed::Needed,
                ForwardedClaim::Declined => StepNeed::Unneeded,
            }),
            CopyStep::Update(..) => Ok(need_of_update(reason)),
            CopyStep::Withdraw => Ok(StepNeed::Needed),
            CopyStep::Resend(..) | CopyStep::Leave => Ok(StepNeed::Unneeded),
        }
    }

    /// Record a copy of `local` at `registration` under a claim of `lease`, when
    /// it advertises the creation of subscriptions (clause 5.8.1.4) and no copy
    /// is recorded there.
    ///
    /// # Errors
    ///
    /// Propagates the failure to mint an identifier and to record the claim.
    pub(crate) async fn claim_placement(
        &self,
        local: &Identifier,
        registration: &ContextSourceRegistration,
        lease: Duration,
    ) -> Result<ForwardedClaim, SubscriptionForwardingError> {
        match SubscriptionForwardAdmission::of_creation(registration) {
            SubscriptionForwardAdmission::Forwarded => self.claim_copy(local, &registration.id, lease).await,
            SubscriptionForwardAdmission::NotAdvertised => {
                debug!(subscription = %local, registration = %registration.id, "registration does not advertise createSubscription");
                Ok(ForwardedClaim::Declined)
            }
        }
    }

    /// Bring the recorded copy of `local` at `registration` to what `rule`, the
    /// subscription and the registration call for, after the steps of the same
    /// copy ahead of this one. The background pass leaves a copy such a step holds
    /// alone, and its source with it, since the step may be waiting for that.
    ///
    /// # Errors
    ///
    /// Propagates the failure to read the copy and what it is written from, to
    /// write the copy, and to read or write the mappings, the ledgers and the
    /// routes. What the source answered is no error: it is recorded.
    pub(crate) async fn bring_copy(
        self: &Arc<Self>,
        local: &Identifier,
        registration: &Identifier,
        rule: &CopyRule,
        sender: CopySender,
    ) -> Result<SourceVerdict, SubscriptionForwardingError> {
        let copy = (local.clone(), registration.clone());
        let step = match sender {
            CopySender::Step => Some(self.copy_steps.async_lock(copy).await),
            CopySender::BackgroundPass => self.copy_steps.try_lock(copy),
        };
        let Some(_step) = step else {
            debug!(subscription = %local, %registration, "a copy is left to the step that is bringing it up to date");
            return Ok(SourceVerdict::Withheld);
        };
        let Some(situation) = self.situation(local, registration, rule, sender).await? else {
            return Ok(SourceVerdict::Ruled);
        };
        match situation.step() {
            CopyStep::Place | CopyStep::Leave => Ok(SourceVerdict::Ruled),
            CopyStep::Resend(copy, claim) => self.resend(&situation, copy, claim).await,
            CopyStep::Update(copy, debt) => self.update_copy(&situation, copy, debt).await,
            CopyStep::Withdraw => self.withdraw_copy(local, &situation.registration, sender).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        copy_rule::CopyDemand,
        copy_step::{CopyStep, StepNeed, need_of_update, step_for},
        forwarded_claim::OpenClaim,
        mapping::RecordedCopy,
        redirect_ledger::DebtKey,
    };
    use andromeda_ngsi_ld_model::notification::CsrTriggerReason;
    use enumset::EnumSet;

    fn recorded(debt: Option<i64>, claim: Option<OpenClaim>) -> RecordedCopy {
        RecordedCopy {
            remote: "urn:ngsi-ld:Subscription:forwarded-1".parse().expect("valid URI"),
            held: EnumSet::empty(),
            debt: debt.map(DebtKey::from),
            claim,
            refused_since: None,
        }
    }

    /// Clause 5.8.1.4 places, updates and deletes a copy as a registration
    /// starts to match, changes and stops matching, and a source that holds the
    /// copy as it stands is sent nothing.
    #[test]
    fn a_step_brings_a_source_to_the_copy_it_is_to_hold() {
        let settled = recorded(None, None);
        let owing = recorded(Some(7), None);
        let claimed = recorded(Some(7), Some(OpenClaim::Recorded));
        for (demand, copy, step) in [
            (CopyDemand::Wanted, None, CopyStep::Place),
            (CopyDemand::Wanted, Some(&settled), CopyStep::Leave),
            (CopyDemand::Wanted, Some(&owing), CopyStep::Update(&owing, DebtKey::from(7))),
            (CopyDemand::Wanted, Some(&claimed), CopyStep::Resend(&claimed, &OpenClaim::Recorded)),
            (CopyDemand::Retained, None, CopyStep::Leave),
            (CopyDemand::Retained, Some(&settled), CopyStep::Leave),
            (CopyDemand::Retained, Some(&owing), CopyStep::Update(&owing, DebtKey::from(7))),
            (CopyDemand::Retained, Some(&claimed), CopyStep::Resend(&claimed, &OpenClaim::Recorded)),
            (CopyDemand::Unwanted, None, CopyStep::Leave),
            (CopyDemand::Unwanted, Some(&settled), CopyStep::Withdraw),
            (CopyDemand::Unwanted, Some(&claimed), CopyStep::Withdraw),
        ] {
            pretty_assertions::assert_eq!(step_for(demand, copy), step, "{demand:?} over {copy:?}");
        }
    }
    /// The companion an update of the subscription wrote is notified of every
    /// registration it matches as newly matching, and the update sends each copy
    /// itself.
    #[test]
    fn a_registration_that_newly_matches_has_an_owed_copy_updated_by_the_change_that_owes_it() {
        for (reason, need) in [
            (Some(CsrTriggerReason::NewlyMatching), StepNeed::Unneeded),
            (Some(CsrTriggerReason::Updated), StepNeed::Needed),
            (Some(CsrTriggerReason::NoLongerMatching), StepNeed::Needed),
            (None, StepNeed::Needed),
        ] {
            pretty_assertions::assert_eq!(need_of_update(reason), need, "{reason:?}");
        }
    }
}
