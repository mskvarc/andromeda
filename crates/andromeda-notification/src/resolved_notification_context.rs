//! The `@context` a notification is rendered under.
//!
//! A `jsonldContext` found unreadable names a notification that failed, so it
//! is recorded as one: the subscription's `lastFailure` and `timesFailed`
//! report it, exactly as a failed delivery would. The periodic senders
//! (clause 5.8.6 `timeInterval`, clause 5.11.7) resolve after claiming the
//! slot and record with what the claim left to record. The on-change sender
//! resolves before claiming, so a notification it cannot build takes no
//! throttling slot, and the failure is recorded only when the subscription
//! would have been allowed to send it.

use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::notification_context::NotificationContext;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_subscription::{
    notification_slot::{NotificationOutcome, NotificationSlot, NotificationSlotGate, OutcomeRecord, Suppression},
    outcome_tally::OutcomeTally,
    store::notification_accounting::NotificationAccounting,
};
use iri_rs::IriBuf;
use tracing::{debug, warn};

/// The notification `@context` of the subscription `subscription_id`, whose
/// `jsonldContext` is `jsonld_context` and whose slot on `target` is claimed,
/// its outcome to be recorded with `record`.
///
/// Answers `None` when the `jsonldContext` names a document that cannot be
/// loaded (clause 5.5.6), after recording the claimed notification as failed.
pub(crate) async fn claimed_notification_context(
    engine: &JsonLdEngine,
    jsonld_context: Option<&IriBuf>,
    accounting: &dyn NotificationAccounting,
    target: &ContextTarget,
    subscription_id: &Identifier,
    record: OutcomeRecord,
) -> Option<NotificationContext> {
    match NotificationContext::resolve(jsonld_context, engine).await {
        Ok(context) => Some(context),
        Err(error) => {
            warn!(subscription = %subscription_id, %error, "the jsonldContext of the subscription cannot be loaded");
            record_failure(accounting, target, subscription_id, record).await;
            None
        }
    }
}

/// What resolving the context of a notification whose slot is not yet claimed
/// came to.
pub(crate) enum UnclaimedContext {
    /// The context is loaded; the caller goes on to claim the slot.
    Resolved(NotificationContext),
    /// The context cannot be loaded and the failure is recorded.
    Failed,
    /// The context cannot be loaded, but the gate would have refused the
    /// notification anyway, for the reason carried, so nothing is recorded.
    Suppressed(Suppression),
}

/// The notification `@context` of the subscription `subscription_id`, whose
/// `jsonldContext` is `jsonld_context`, before its slot on `target` is
/// claimed under `gate`.
///
/// A `jsonldContext` that cannot be loaded (clause 5.5.6) is recorded as a
/// failed notification only when `gate`, with its stamping removed, admits
/// one: clause 5.8.6 updates `lastFailure` for a notification that was sent,
/// and a `throttling` window or `cooldown` stops one from being sent. The slot
/// is never taken.
pub(crate) async fn unclaimed_notification_context(
    engine: &JsonLdEngine,
    jsonld_context: Option<&IriBuf>,
    accounting: &dyn NotificationAccounting,
    target: &ContextTarget,
    subscription_id: &Identifier,
    gate: NotificationSlotGate,
) -> UnclaimedContext {
    match NotificationContext::resolve(jsonld_context, engine).await {
        Ok(context) => UnclaimedContext::Resolved(context),
        Err(error) => {
            warn!(subscription = %subscription_id, %error, "the jsonldContext of the subscription cannot be loaded");
            match accounting.claim_notification_slot(target, subscription_id, gate.unstamped()).await {
                Ok(NotificationSlot::Claimed(_)) => {
                    record_failure(accounting, target, subscription_id, OutcomeRecord::OutcomeOnly).await;
                    UnclaimedContext::Failed
                }
                Ok(NotificationSlot::Suppressed(suppression)) => UnclaimedContext::Suppressed(suppression),
                Err(error) => {
                    debug!(subscription = %subscription_id, %error, "failed to probe the notification slot");
                    UnclaimedContext::Failed
                }
            }
        }
    }
}

/// Record the notification of `subscription_id` as failed with `record`.
async fn record_failure(accounting: &dyn NotificationAccounting, target: &ContextTarget, subscription_id: &Identifier, record: OutcomeRecord) {
    if let Err(error) = accounting
        .record_outcomes(target, subscription_id, OutcomeTally::new(NotificationOutcome::Failure, record))
        .await
    {
        debug!(subscription = %subscription_id, %error, "failed to record the notification failure");
    }
}

#[cfg(test)]
mod tests {
    use crate::resolved_notification_context::{UnclaimedContext, claimed_notification_context, unclaimed_notification_context};
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_jsonld::engine::processor::JsonLdEngine;
    use andromeda_ngsi_ld_lexicon::identifier::Identifier;
    use andromeda_subscription::{
        error::SubscriptionError,
        notification_slot::{DeliveryStamps, NotificationOutcome, NotificationSlot, NotificationSlotGate, OutcomeRecord, Suppression},
        outcome_tally::OutcomeTally,
        store::notification_accounting::NotificationAccounting,
    };
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use iri_rs::IriBuf;
    use std::sync::Mutex;

    /// A store recording every outcome written to it, which answers each slot
    /// claim with `slot`.
    struct FailureRecordingStore {
        slot: NotificationSlot,
        failures: Mutex<Vec<(Identifier, OutcomeTally)>>,
    }

    impl FailureRecordingStore {
        fn answering(slot: NotificationSlot) -> FailureRecordingStore {
            FailureRecordingStore {
                slot,
                failures: Mutex::new(Vec::new()),
            }
        }

        /// A store whose every slot is free.
        fn with_free_slots() -> FailureRecordingStore {
            FailureRecordingStore::answering(NotificationSlot::Claimed(OutcomeRecord::OutcomeOnly))
        }

        fn failures(&self) -> Vec<(Identifier, OutcomeTally)> {
            self.failures.lock().expect("the failure record is never poisoned").clone()
        }
    }

    #[async_trait]
    impl NotificationAccounting for FailureRecordingStore {
        async fn claim_notification_slot(
            &self,
            _target: &ContextTarget,
            _id: &Identifier,
            _gate: NotificationSlotGate,
        ) -> Result<NotificationSlot, SubscriptionError> {
            Ok(self.slot)
        }

        async fn record_outcomes(&self, _target: &ContextTarget, id: &Identifier, tally: OutcomeTally) -> Result<(), SubscriptionError> {
            self.failures.lock().expect("the failure record is never poisoned").push((id.clone(), tally));
            Ok(())
        }
    }

    fn offline_engine() -> JsonLdEngine {
        JsonLdEngine::builder().allow_remote(false).build().expect("the offline engine builds")
    }

    fn subscription() -> Identifier {
        "urn:ngsi-ld:Subscription:periodic".parse().expect("a valid identifier")
    }

    fn counting_record() -> OutcomeRecord {
        OutcomeRecord::CountingNotification {
            notified_at: DateTime::<Utc>::UNIX_EPOCH,
        }
    }

    /// Clause 5.5.6: a claimed notification whose `jsonldContext` cannot be
    /// loaded is not sent, and it is recorded on the subscription as a failed
    /// notification, with what its claim left the outcome to record.
    #[tokio::test]
    async fn an_unloadable_jsonld_context_records_the_notification_as_failed() {
        let store = FailureRecordingStore::with_free_slots();
        let unreachable = IriBuf::new("https://example.com/unreachable.jsonld".to_owned()).expect("a valid IRI");

        let context = claimed_notification_context(
            &offline_engine(),
            Some(&unreachable),
            &store,
            &ContextTarget::Live,
            &subscription(),
            counting_record(),
        )
        .await;

        assert!(context.is_none());
        pretty_assertions::assert_eq!(
            store.failures(),
            vec![(subscription(), OutcomeTally::new(NotificationOutcome::Failure, counting_record()))]
        );
    }

    async fn unclaimed(store: &FailureRecordingStore, jsonld_context: Option<&IriBuf>) -> UnclaimedContext {
        unclaimed_notification_context(
            &offline_engine(),
            jsonld_context,
            store,
            &ContextTarget::Live,
            &subscription(),
            NotificationSlotGate::default(),
        )
        .await
    }

    fn unreachable_context() -> IriBuf {
        IriBuf::new("https://example.com/unreachable.jsonld".to_owned()).expect("a valid IRI")
    }

    /// Clause 5.8.6: a notification the gate admits but whose context cannot be
    /// loaded is recorded as failed with the outcome alone, so it counts no
    /// notification and moves no `lastNotification` a `throttling` window reads.
    #[tokio::test]
    async fn an_unloadable_context_before_the_claim_records_the_outcome_alone_when_the_gate_admits() {
        let store = FailureRecordingStore::with_free_slots();

        let resolved = unclaimed(&store, Some(&unreachable_context())).await;

        assert!(matches!(resolved, UnclaimedContext::Failed));
        pretty_assertions::assert_eq!(
            store.failures(),
            vec![(subscription(), OutcomeTally::new(NotificationOutcome::Failure, OutcomeRecord::OutcomeOnly))]
        );
    }

    /// A notification a `throttling` window or `cooldown` refuses is not sent,
    /// so its unloadable context records nothing.
    #[tokio::test]
    async fn an_unloadable_context_before_the_claim_records_nothing_when_the_gate_refuses() {
        let refusal = Suppression::Windowed(DeliveryStamps::default());
        let store = FailureRecordingStore::answering(NotificationSlot::Suppressed(refusal));

        let resolved = unclaimed(&store, Some(&unreachable_context())).await;

        assert!(matches!(resolved, UnclaimedContext::Suppressed(suppression) if suppression == refusal));
        pretty_assertions::assert_eq!(store.failures(), Vec::new());
    }

    /// A loadable context leaves the slot untouched and records nothing.
    #[tokio::test]
    async fn a_loadable_context_before_the_claim_touches_nothing() {
        let store = FailureRecordingStore::with_free_slots();

        let resolved = unclaimed(&store, None).await;

        assert!(matches!(resolved, UnclaimedContext::Resolved(_)));
        pretty_assertions::assert_eq!(store.failures(), Vec::new());
    }

    /// A readable `jsonldContext` records nothing: the delivery outcome is
    /// recorded once the notification is sent.
    #[tokio::test]
    async fn a_readable_jsonld_context_records_nothing() {
        let store = FailureRecordingStore::with_free_slots();

        let context = claimed_notification_context(&offline_engine(), None, &store, &ContextTarget::Live, &subscription(), counting_record()).await;

        assert!(context.is_some());
        pretty_assertions::assert_eq!(store.failures(), Vec::new());
    }
}
