//! Placing, updating and removing reduced copies at context sources as the
//! companion's notifications report which registrations match
//! (clause 5.8.1.4, `localOnly=false`).

use crate::{
    error::SubscriptionForwardingError,
    inbound::InboundCsourceNotification,
    participation::stays_local,
    reduced_copy::FilterCarriage,
    service::SubscriptionForwardingService,
};
use andromeda_federation::subscription::{SubscriptionForward, SubscriptionForwardAdmission};
use andromeda_jsonld::context_spec::ContextSpec;
use andromeda_ngsi_ld_compaction::name_compaction::NameCompaction;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    notification::CsrTriggerReason,
    received::ReceivedElement,
    registration::{ContextSourceRegistration, forwarding_mode::ForwardingMode},
    subscription::Subscription,
};
use andromeda_subscription::{deleted_members::DeletedMembers, forwarding_hook::ForwardedCopy};
use chrono::Utc;
use tracing::{debug, warn};

/// How every copy of one subscription is written, whichever request or
/// notification led to its placement or update.
pub(crate) struct CopyForm {
    /// How the copy carries the subscription's filters, as its resolved
    /// `splitEntities` prescribes.
    pub(crate) carriage: FilterCarriage,
    /// The `@context` the copy's terms are written under, the subscription's
    /// own `jsonldContext`.
    pub(crate) context: ContextSpec,
}

/// What one registration named in a companion notification calls for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForwardDecision {
    /// Place a new reduced copy at the source.
    Create,
    /// Update the copy the source already holds.
    Update {
        /// The identifier of the copy at the source.
        remote: Identifier,
    },
    /// Remove the copy the source holds.
    Delete {
        /// The identifier of the copy at the source.
        remote: Identifier,
    },
    /// Nothing to do: an auxiliary registration whose source holds no copy, or
    /// a change to a source holding none.
    Nothing,
}

/// Decide what a trigger reason calls for, given whether a copy already exists
/// at the registration's source (clause 5.8.1.4).
pub(crate) fn decide(trigger: CsrTriggerReason, mode: ForwardingMode, existing: Option<Identifier>) -> ForwardDecision {
    // Clause 5.8.1.4 names exclusive, redirect and inclusive registrations, so
    // an auxiliary source never receives a subscription, and one whose
    // registration became auxiliary is relieved of the copy it holds.
    if mode == ForwardingMode::Auxiliary {
        return existing.map_or(ForwardDecision::Nothing, |remote| ForwardDecision::Delete { remote });
    }
    match (trigger, existing) {
        // A registration that changed into matching is, for this broker, newly matching.
        (CsrTriggerReason::NewlyMatching | CsrTriggerReason::Updated, None) => ForwardDecision::Create,
        (CsrTriggerReason::Updated, Some(remote)) => ForwardDecision::Update { remote },
        (CsrTriggerReason::NoLongerMatching, Some(remote)) => ForwardDecision::Delete { remote },
        // The copy was placed when the subscription was created (or the
        // registration was already reported): a source that holds one is
        // neither given a second one nor sent an update it has no change for,
        // and a source that holds none has nothing to be relieved of.
        (CsrTriggerReason::NewlyMatching, Some(_)) | (CsrTriggerReason::NoLongerMatching, None) => ForwardDecision::Nothing,
    }
}

impl SubscriptionForwardingService {
    /// Look a registration up by identifier.
    pub(crate) async fn stored_registration(&self, registration: &Identifier) -> Result<Option<ContextSourceRegistration>, SubscriptionForwardingError> {
        self.directory.get(registration).await.map_err(SubscriptionForwardingError::from)
    }

    /// How every copy of `subscription` is written.
    pub(crate) fn copy_form(&self, subscription: &Subscription) -> CopyForm {
        CopyForm {
            carriage: FilterCarriage::for_split(self.federation.split_entities(subscription.delivery.split_entities)),
            context: ContextSpec::for_subscription_context(subscription.delivery.jsonld_context.as_ref()),
        }
    }

    /// The compaction of `context`, which spells the filters of a copy written under it.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionForwardingError::JsonLd`] when the context does not resolve or does not process.
    pub(crate) async fn names_of(&self, context: &ContextSpec) -> Result<NameCompaction, SubscriptionForwardingError> {
        Ok(NameCompaction::new(self.engine.compactor(context).processed_context().await?))
    }

    /// Carry out one decision for `subscription` at `registration`; `deleted`
    /// names the members the local update removed, which an update of the
    /// copy sends as deletions.
    ///
    /// The copy is written under the subscription's own `jsonldContext`,
    /// whichever request or notification led to the placement: the stored
    /// subscription names its terms expanded, and clause 5.8.1.4 initialises
    /// `jsonldContext` from the `@context` applicable for the subscription, so
    /// a copy placed when the subscription is created and one placed when a
    /// registration starts to match later are the same document.
    pub(crate) async fn apply_forward_decision(
        &self,
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        decision: ForwardDecision,
        deleted: &DeletedMembers,
    ) -> Result<(), SubscriptionForwardingError> {
        let held = |remote| ForwardedCopy {
            registration: registration.id.clone(), // clone: a copy owns the registration it names
            remote_subscription: remote,
        };
        match decision {
            ForwardDecision::Create => self.place_copy(subscription, registration).await,
            ForwardDecision::Update { remote } => self.follow_copy(subscription, registration, &held(remote), deleted).await,
            ForwardDecision::Delete { remote } => self.withdraw_copy(&subscription.id, registration, &held(remote)).await,
            ForwardDecision::Nothing => Ok(()),
        }
    }

    /// Delete `copy` of `local` at `registration`'s source, and forget its
    /// mapping and its route. A copy the source could not delete is forgotten
    /// too, and the notifications it still sends are refused.
    ///
    /// # Errors
    ///
    /// Propagates the mapping-store and router failures.
    pub(crate) async fn withdraw_copy(
        &self,
        local: &Identifier,
        registration: &ContextSourceRegistration,
        copy: &ForwardedCopy,
    ) -> Result<(), SubscriptionForwardingError> {
        let forwarded = self
            .federation
            .forward_subscription(
                registration,
                SubscriptionForward::Delete {
                    remote_id: &copy.remote_subscription,
                },
            )
            .await;
        if forwarded.admission == SubscriptionForwardAdmission::Forwarded
            && let Some(failure) = forwarded.failure()
        {
            warn!(subscription = %local, registration = %registration.id, %failure, "reduced subscription copy could not be deleted at the source");
        }
        self.mappings.remove_forwarded(local, copy).await?;
        self.router.unregister(&copy.remote_subscription).await
    }

    /// Withdraw `copy` of `subscription` from `registration`'s source and place
    /// it again, as for a registration found matching with no copy there: as
    /// the subscription stands, notifying the current receiver, under an
    /// identifier minted for it.
    ///
    /// # Errors
    ///
    /// As [`SubscriptionForwardingService::withdraw_copy`] and
    /// [`SubscriptionForwardingService::place_copy`].
    pub(crate) async fn place_again(
        &self,
        subscription: &Subscription,
        registration: &ContextSourceRegistration,
        copy: &ForwardedCopy,
    ) -> Result<(), SubscriptionForwardingError> {
        self.withdraw_copy(&subscription.id, registration, copy).await?;
        match decide(CsrTriggerReason::NewlyMatching, registration.access.mode.unwrap_or_default(), None) {
            ForwardDecision::Create => self.place_copy(subscription, registration).await,
            ForwardDecision::Update { .. } | ForwardDecision::Delete { .. } | ForwardDecision::Nothing => Ok(()),
        }
    }

    /// Handle a notification of a companion subscription: every registration it
    /// names is given, updated on, or relieved of a reduced copy.
    ///
    /// The notification only says which registrations changed and why. Each
    /// one is read back from the registration store, as the placement at
    /// creation reads it: the notification writes a registration compacted
    /// under the companion's `@context`, while the stored subscription names
    /// its entity types and attributes expanded, and the reduction compares
    /// the two. A registration the store no longer holds has had its copies
    /// torn down with it.
    ///
    /// # Errors
    ///
    /// Returns [`SubscriptionForwardingError::UnknownSubscription`] when the
    /// notification names a companion this broker holds no local subscription
    /// for. Propagates the mapping-store, federation, subscription-store and
    /// serialisation failures raised while placing, updating or removing the
    /// reduced copies the notification calls for.
    pub async fn handle_csource_notification(&self, notification: &InboundCsourceNotification) -> Result<(), SubscriptionForwardingError> {
        let Some(local) = self.mappings.local_of_companion(&notification.subscription_id).await? else {
            return Err(SubscriptionForwardingError::UnknownSubscription {
                subscription: notification.subscription_id.clone(), // clone: the returned error outlives the borrowed notification
            });
        };
        let Some(stored) = self.lookup.get(&self.live_target, &local).await? else {
            debug!(subscription = %local, "companion notification for a subscription that no longer exists");
            return Ok(());
        };
        let subscription = stored.subscription;
        // An expiry withdraws the copies before the companion, so a
        // notification the companion sent meanwhile places nothing.
        if stays_local(&subscription, Utc::now()) {
            debug!(subscription = %local, "companion notification for a subscription out of distributed operations");
            return Ok(());
        }
        let Some(trigger) = notification.trigger_reason else {
            return Ok(());
        };
        // The copies the local subscription holds are read once: the
        // registrations one notification names are distinct, so a decision
        // taken for one leaves the copy of another as it was read.
        let copies = self.mappings.forwarded_of(&local).await?;
        for element in &notification.data {
            let notified = match element {
                ReceivedElement::Read(registration) => registration,
                ReceivedElement::Refused(refusal) => {
                    warn!(subscription = %local, %refusal, "companion notification carried a registration that does not parse");
                    continue;
                }
            };
            let Some(registration) = self.stored_registration(&notified.id).await? else {
                debug!(subscription = %local, registration = %notified.id, "companion notification names a registration that no longer exists");
                continue;
            };
            let existing = copies
                .iter()
                .find(|copy| copy.registration == registration.id)
                .map(|copy| copy.remote_subscription.clone());
            let decision = decide(trigger, registration.access.mode.unwrap_or_default(), existing);
            // A registration change deletes nothing of the subscription.
            self.apply_forward_decision(&subscription, &registration, decision, &DeletedMembers::default())
                .await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::forwarder::{ForwardDecision, decide};
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_ngsi_ld_model::{notification::CsrTriggerReason, registration::forwarding_mode::ForwardingMode};

    fn remote() -> Identifier {
        "urn:ngsi-ld:Subscription:forwarded-1".parse().expect("valid URI")
    }

    #[test]
    fn the_decision_table_follows_clause_5_8_1_4() {
        for mode in [ForwardingMode::Inclusive, ForwardingMode::Exclusive, ForwardingMode::Redirect] {
            pretty_assertions::assert_eq!(decide(CsrTriggerReason::NewlyMatching, mode, None), ForwardDecision::Create);
            pretty_assertions::assert_eq!(decide(CsrTriggerReason::NewlyMatching, mode, Some(remote())), ForwardDecision::Nothing);
            pretty_assertions::assert_eq!(
                decide(CsrTriggerReason::Updated, mode, Some(remote())),
                ForwardDecision::Update { remote: remote() }
            );
            pretty_assertions::assert_eq!(decide(CsrTriggerReason::Updated, mode, None), ForwardDecision::Create);
            pretty_assertions::assert_eq!(
                decide(CsrTriggerReason::NoLongerMatching, mode, Some(remote())),
                ForwardDecision::Delete { remote: remote() }
            );
            pretty_assertions::assert_eq!(decide(CsrTriggerReason::NoLongerMatching, mode, None), ForwardDecision::Nothing);
        }
    }

    /// Clause 5.8.1.4 has a copy at exclusive, redirect and inclusive sources
    /// alone, so an auxiliary source is given none and one that holds a copy,
    /// its registration having become auxiliary, is relieved of it.
    #[test]
    fn an_auxiliary_registration_never_keeps_a_subscription() {
        for trigger in [CsrTriggerReason::NewlyMatching, CsrTriggerReason::Updated, CsrTriggerReason::NoLongerMatching] {
            pretty_assertions::assert_eq!(decide(trigger, ForwardingMode::Auxiliary, None), ForwardDecision::Nothing);
            pretty_assertions::assert_eq!(
                decide(trigger, ForwardingMode::Auxiliary, Some(remote())),
                ForwardDecision::Delete { remote: remote() }
            );
        }
    }
}
