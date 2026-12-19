//! Periodic context source notifications (ETSI GS CIM 009 clauses 5.11.2.4 and
//! 5.11.7).
//!
//! A subscription carrying a `timeInterval` is notified "periodically,
//! initially on subscription and when the time interval (in seconds) specified
//! in such value field is reached, independent of any changes to the set of
//! Context Source registrations". The initial notification is sent as the
//! subscription is created, by the same path that answers clause 5.11.3.4's
//! update; what is left here is the elapsed interval, and the matching, the
//! trimming and the sending are the ones the change-driven path uses.

use crate::{
    csource_delivery::CsourceNotificationDelivery,
    csource_match_set::matching_registrations,
    delivered_notification::DeliveredNotification,
    error::NotificationError,
    prepared_notification::PreparedNotification,
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_model::{notification::CsrTriggerReason, registration::ContextSourceRegistration};
use andromeda_registration::store::registration_directory::RegistrationDirectory;
use andromeda_subscription::{
    compilation::compile_csource_subscription,
    store::{interval_schedule::IntervalSchedule, notification_accounting::NotificationAccounting},
    stored_subscription::StoredSubscription,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::{DateTime, Utc};
use std::sync::Arc;
use tracing::error;

/// Evaluation of due context-source interval subscriptions, one subscription
/// at a time; how many run at once is the caller's to bound.
///
/// Each evaluation runs in three phases (prepare, send, record), so a caller
/// can keep the store phases apart from the send that waits on the endpoint.
pub struct CsourceIntervalNotificationOperation {
    /// The tenant branch the due subscriptions are read from.
    target: ContextTarget,
    /// The store the due subscriptions are read from.
    schedule: Arc<dyn IntervalSchedule>,
    /// The store the matching registrations are read from.
    directory: Arc<dyn RegistrationDirectory>,
    /// The delivery half every context source notification goes through.
    delivery: CsourceNotificationDelivery,
}

impl CsourceIntervalNotificationOperation {
    /// Construct interval evaluation reading the due subscriptions from
    /// `schedule`, the registrations they match from `directory`, and claiming
    /// and recording each notification on `accounting`.
    pub fn new(
        target: ContextTarget,
        schedule: Arc<dyn IntervalSchedule>,
        accounting: Arc<dyn NotificationAccounting>,
        directory: Arc<dyn RegistrationDirectory>,
        engine: JsonLdEngine,
        transport: Arc<TransportDispatcher>,
        tenant: TenantRef,
    ) -> CsourceIntervalNotificationOperation {
        CsourceIntervalNotificationOperation {
            target: target.clone(),
            schedule,
            directory,
            delivery: CsourceNotificationDelivery::new(target, accounting, engine, transport, tenant),
        }
    }

    /// Every context-source interval subscription owed a grid point at
    /// `cutoff`.
    ///
    /// # Errors
    ///
    /// Returns [`NotificationError::Subscription`] when the subscription store
    /// cannot report the due interval subscriptions.
    pub async fn due(&self, cutoff: DateTime<Utc>) -> Result<Vec<StoredSubscription>, NotificationError> {
        Ok(self.schedule.find_due_interval_subscriptions(&self.target, cutoff).await?)
    }

    /// Prepare the notification of one subscription found due, of the
    /// registrations it matches now: read them, then claim its slot and write
    /// its notification.
    ///
    /// Answers `None` when nothing is to be sent. The notification answered is
    /// sent with [`CsourceIntervalNotificationOperation::send`] and its outcome
    /// recorded with [`CsourceIntervalNotificationOperation::record`].
    ///
    /// Clause 5.11.7 makes the periodic notification independent of any change
    /// to the set of registrations, so an interval that elapses over an empty
    /// match set still sends, with an empty `data`, which is the current answer
    /// to what the subscription asked. Registration lookup and serialization
    /// failures are logged, and touch no other subscription.
    pub async fn prepare(&self, stored: StoredSubscription) -> Option<PreparedNotification> {
        let compiled = compile_csource_subscription(&stored.subscription);
        let matching = match matching_registrations(self.directory.as_ref(), &compiled).await {
            Ok(matching) => matching,
            Err(error) => {
                error!("Failed to fetch CSRs for interval subscription {}: {}", compiled.id, error);
                return None;
            }
        };
        let notified: Vec<&ContextSourceRegistration> = matching.iter().collect();
        let data = match self.delivery.notified_registrations(&notified, &compiled).await {
            Ok(data) => data,
            Err(error) => {
                error!("Failed to serialize CSRs for interval subscription {}: {}", compiled.id, error);
                return None;
            }
        };
        // Clause 5.3.3: `newlyMatching` describes the registrations that
        // match the subscription now, which is what a periodic
        // notification reports whether or not the set has changed.
        self.delivery.prepare(&compiled, data, CsrTriggerReason::NewlyMatching).await
    }

    /// Send `prepared` over its endpoint's binding, answering the outcome to
    /// record; reaches no store.
    pub async fn send(&self, prepared: PreparedNotification) -> DeliveredNotification {
        self.delivery.send(prepared).await
    }

    /// Record the outcome `delivered` on its subscription (clause 5.11.7).
    pub async fn record(&self, delivered: DeliveredNotification) {
        self.delivery.record(delivered).await;
    }

    /// The earliest instant some active context-source interval subscription is
    /// next due after `cutoff`, or `None` when this tenant has none.
    ///
    /// # Errors
    ///
    /// Returns [`NotificationError::Subscription`] when the store cannot report
    /// the next due instant.
    pub async fn next_due(&self, cutoff: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, NotificationError> {
        self.schedule.next_interval_due(&self.target, cutoff).await.map_err(NotificationError::from)
    }
}
