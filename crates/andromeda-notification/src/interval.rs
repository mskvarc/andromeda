//! Periodic (`timeInterval`) entity notification evaluation (clause 5.8.6).

use crate::{
    delivered_notification::DeliveredNotification,
    error::NotificationError,
    interval_candidates::IntervalCandidates,
    interval_match::matching_entities,
    interval_payload::PeriodicPayload,
    prepared_notification::PreparedNotification,
    resolved_notification_context::claimed_notification_context,
};
use andromeda_context_space::{context_target::ContextTarget, snapshot_target::SnapshotTarget};
use andromeda_delivery::{dispatch::TransportDispatcher, endpoint::transport::parse_endpoint_transport, request::NotificationDelivery};
use andromeda_entity::{port::entity_system_times_reader::EntitySystemTimesReader, query::EntityQueryService};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_model::subscription::Subscription;
use andromeda_ngsi_ld_render::{geometry_selection::GeometrySelection, notification_data::DataShape};
use andromeda_subscription::{
    compilation::compile_subscription,
    notification_slot::{NotificationCadence, NotificationOutcome, NotificationSlot, NotificationSlotGate, OutcomeRecord},
    outcome_tally::OutcomeTally,
    store::{interval_schedule::IntervalSchedule, notification_accounting::NotificationAccounting},
    stored_subscription::StoredSubscription,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use chrono::{DateTime, Utc};
use std::sync::Arc;
use tracing::{debug, error};

/// The instants of one evaluation of a due subscription.
#[derive(Clone, Copy, Debug)]
struct IntervalTick {
    /// The grid point it was found due at.
    cutoff: DateTime<Utc>,
    /// The instant its entities were read and matched at.
    at: DateTime<Utc>,
}

/// Evaluation of due entity interval subscriptions, one subscription at a
/// time; how many run at once is the caller's to bound.
///
/// Each evaluation runs in three phases (prepare, send, record), so a caller
/// can keep the store phases apart from the send that waits on the endpoint.
pub struct IntervalNotificationOperation {
    /// The branch the due subscriptions are read, claimed and evaluated on;
    /// its Snapshot, when it has one, is stamped on each delivery.
    target: ContextTarget,
    /// Due-subscription reads and tick records.
    schedule: Arc<dyn IntervalSchedule>,
    /// Slot claims and outcome records.
    accounting: Arc<dyn NotificationAccounting>,
    /// System-attribute reads of the matched entities.
    entity_system_times: Arc<dyn EntitySystemTimesReader>,
    /// The paged read of the candidate entities a subscription matches,
    /// language targeting, and linked-entity resolution for the payload.
    entity_query: Arc<EntityQueryService>,
    /// Sends each notification over its endpoint's binding.
    transport: Arc<TransportDispatcher>,
    /// Compacts the notification payload.
    engine: JsonLdEngine,
    /// The tenant named in each delivery request.
    tenant: TenantRef,
}

/// Focused capabilities used by periodic entity-notification evaluation.
pub struct IntervalNotificationDeps {
    /// The branch the due subscriptions are evaluated on.
    pub target: ContextTarget,
    /// The entity subscriptions due, and the grid points they answered
    /// without a notification.
    pub schedule: Arc<dyn IntervalSchedule>,
    /// Where each notification claims its subscription's slot and records its
    /// outcome.
    pub accounting: Arc<dyn NotificationAccounting>,
    /// Entity system-attribute reads.
    pub entity_system_times: Arc<dyn EntitySystemTimesReader>,
    /// The paged read of the entities a subscription matches, and
    /// linked-entity resolution for `join`, composed as a change-driven
    /// notification's is.
    pub entity_query: Arc<EntityQueryService>,
    /// Tenant JSON-LD processor.
    pub engine: JsonLdEngine,
    /// Selected notification delivery capability.
    pub transport: Arc<TransportDispatcher>,
    /// Tenant partition for delivery metadata.
    pub tenant: TenantRef,
}

impl IntervalNotificationOperation {
    /// Construct interval evaluation over focused entity, subscription, and delivery capabilities.
    #[must_use]
    pub fn new(deps: IntervalNotificationDeps) -> IntervalNotificationOperation {
        IntervalNotificationOperation {
            target: deps.target,
            schedule: deps.schedule,
            accounting: deps.accounting,
            entity_system_times: deps.entity_system_times,
            entity_query: deps.entity_query,
            transport: deps.transport,
            engine: deps.engine,
            tenant: deps.tenant,
        }
    }

    /// Every interval subscription owed a grid point at `cutoff`.
    ///
    /// The grid is anchored on the subscription's creation, so a subscription
    /// evaluated late delays its notification without moving its next grid
    /// point (clause 5.8.6).
    ///
    /// # Errors
    ///
    /// Returns [`NotificationError::Subscription`] when the subscription store
    /// cannot report the due interval subscriptions.
    pub async fn due(&self, cutoff: DateTime<Utc>) -> Result<Vec<StoredSubscription>, NotificationError> {
        Ok(self.schedule.find_due_interval_subscriptions(&self.target, cutoff).await?)
    }

    /// Prepare the notification of one subscription found due at `cutoff`:
    /// read what it matches, then claim its slot and write its notification,
    /// or record that it answered its grid with nothing to send.
    ///
    /// Answers `None` when nothing is to be sent. The notification answered is
    /// sent with [`IntervalNotificationOperation::send`] and its outcome
    /// recorded with [`IntervalNotificationOperation::record`].
    ///
    /// Clause 5.8.6 fixes no instant within the tick, and clause 4.22 makes an
    /// expired Entity or instance invalid, so one instant, taken before the
    /// first read, decides what stands for every statement the store runs, for
    /// the evaluation in memory and for what the notification carries alike.
    ///
    /// A subscription that matched nothing still records `cutoff` as the
    /// instant it answered its grid at, so the sweep stops re-reading it, and
    /// re-running its paged scan, every pass until its next grid point.
    /// Failures (entity lookup, payload assembly, slot claiming, serialization,
    /// endpoint parsing, outcome bookkeeping) are logged, and touch no other
    /// subscription.
    pub async fn prepare(&self, stored: StoredSubscription, cutoff: DateTime<Utc>) -> Option<PreparedNotification> {
        let compiled = compile_subscription(&stored, self.entity_query.language_targeting().matching());
        let sub = &stored.subscription;
        let at = Utc::now();
        let entities = match self.candidates().matching(&compiled, at).await {
            Ok(e) => e,
            Err(e) => {
                error!("IntervalWorker failed to fetch entities for {}: {}", sub.id, e);
                if let Err(e) = self
                    .accounting
                    .record_outcomes(
                        &self.target,
                        &sub.id,
                        OutcomeTally::new(NotificationOutcome::Failure, OutcomeRecord::OutcomeOnly),
                    )
                    .await
                {
                    debug!("Failed to mark failure for {}: {}", sub.id, e);
                }
                return None;
            }
        };

        let entities = match matching_entities(&self.entity_query, &self.target, &compiled, entities, at).await {
            Ok(entities) => entities,
            Err(e) => {
                error!("IntervalWorker failed to read the entities the filter of {} links to: {}", sub.id, e);
                return None;
            }
        };

        if entities.is_empty() {
            // Clause 5.8.6: no matching entities means no notification.
            // The tick is still recorded so the interval is not re-read
            // every pass until it next comes due.
            self.record_tick(sub, cutoff).await;
            return None;
        }

        self.prepare_notification(sub, entities, IntervalTick { cutoff, at }).await
    }

    /// Claim the slot of the due subscription `sub`, which matched `entities`
    /// at `tick`, then write its notification (clause 5.8.6), or answer
    /// `None` when none is to be sent.
    async fn prepare_notification(&self, sub: &Subscription, entities: Vec<EntityState>, tick: IntervalTick) -> Option<PreparedNotification> {
        // Clause 5.8.1.4: once `expiresAt` is reached no notification is sent.
        // The sweep selected the subscription as in force at `cutoff`, but the
        // matching read may have outlasted that, so the send is admitted
        // again at the instant the notification is generated at, the one its
        // `notifiedAt` carries.
        let generated_at = Utc::now();
        if !sub.lifecycle.standing.notifies_at(generated_at) {
            return None;
        }
        // The slot is claimed only once a notification is certain to be sent.
        // Table 5.2.15-1: a periodic subscription carries no `throttling`
        // (Table 5.2.12-1 makes the pair mutually exclusive), but its
        // endpoint's `cooldown` still suppresses a notification that would
        // follow too soon after a failure. A periodic claim records the tick
        // itself, so the send path needs no separate write.
        let gate = NotificationSlotGate::at(tick.cutoff, NotificationCadence::Periodic, sub.notification.endpoint.cooldown.as_ref());
        let record = match self.accounting.claim_notification_slot(&self.target, &sub.id, gate).await {
            Ok(NotificationSlot::Claimed(record)) => record,
            Ok(NotificationSlot::Suppressed(_)) => return None,
            Err(error) => {
                debug!("IntervalWorker failed to claim slot for {}: {}", sub.id, error);
                return None;
            }
        };

        let endpoint_uri = sub.notification.endpoint.uri.url();

        let endpoint_transport = match parse_endpoint_transport(endpoint_uri, sub.notification.endpoint.notifier_info.as_deref()) {
            Ok(t) => t,
            Err(e) => {
                debug!("IntervalWorker: invalid endpoint URI for {}: {}", sub.id, e);
                return None;
            }
        };

        // Clause 5.5.6: a `jsonldContext` that cannot be loaded names no
        // context this notification can be rendered under.
        let context = claimed_notification_context(
            &self.engine,
            sub.delivery.jsonld_context.as_ref(),
            self.accounting.as_ref(),
            &self.target,
            &sub.id,
            record,
        )
        .await?;
        let delivery = NotificationDelivery::builder()
            .endpoint_uri(endpoint_uri)
            .accept(sub.notification.endpoint.accept)
            .receiver_info(sub.notification.endpoint.receiver_info.as_deref())
            .context(&context)
            .tenant(self.tenant.tenant_name())
            .snapshot(self.target.snapshot().map(SnapshotTarget::snapshot_id))
            .timeout(sub.notification.endpoint.timeout.as_ref())
            .subscription_id(&sub.id)
            .build();

        // Table 5.3.1-1: an `application/geo+json` endpoint receives the
        // entities as one `FeatureCollection`.
        let shape = DataShape {
            media_type: delivery.content_type(),
            selection: GeometrySelection::new(None, sub.filters.dataset_id.as_deref().unwrap_or_default()),
            context: delivery.body_context(),
        };
        let data = match self.payload(tick.at).entities(sub, entities, shape).await {
            Ok(data) => data,
            Err(e) => {
                error!("IntervalWorker failed to build notification payload for {}: {}", sub.id, e);
                return None;
            }
        };
        let request = match delivery.notification(data, generated_at) {
            Ok(request) => request,
            Err(e) => {
                error!("Failed to write notification for {}: {}", sub.id, e);
                return None;
            }
        };
        Some(PreparedNotification {
            transport: endpoint_transport,
            request,
            record,
        })
    }

    /// Send `prepared` over its endpoint's binding, answering the outcome to
    /// record; reaches no store.
    pub async fn send(&self, prepared: PreparedNotification) -> DeliveredNotification {
        prepared.send(&self.transport).await
    }

    /// Record the outcome `delivered` on its subscription (clause 5.8.6),
    /// logging a store failure rather than aborting the sweep.
    pub async fn record(&self, delivered: DeliveredNotification) {
        if let Err(e) = self.accounting.record_outcomes(&self.target, &delivered.subscription_id, delivered.tally).await {
            debug!("Failed to record the notification outcome for {}: {}", delivered.subscription_id, e);
        }
    }

    /// The earliest instant some active interval subscription is next due after
    /// `cutoff`, or `None` when this tenant has none.
    ///
    /// # Errors
    ///
    /// Returns [`NotificationError::Subscription`] when the store cannot report
    /// the next due instant.
    pub async fn next_due(&self, cutoff: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, NotificationError> {
        self.schedule.next_interval_due(&self.target, cutoff).await.map_err(NotificationError::from)
    }

    /// The entities a due subscription's notification considers.
    fn candidates(&self) -> IntervalCandidates<'_> {
        IntervalCandidates {
            target: &self.target,
            entity_query: &self.entity_query,
        }
    }

    /// What a due subscription's notification carries of the entities it
    /// matched at `at`.
    fn payload(&self, at: DateTime<Utc>) -> PeriodicPayload<'_> {
        PeriodicPayload {
            target: &self.target,
            engine: &self.engine,
            entity_system_times: self.entity_system_times.as_ref(),
            entity_query: &self.entity_query,
            at,
        }
    }

    /// Record `cutoff` as the instant a due subscription answered its grid at
    /// without a notification, logging a store failure rather than aborting
    /// the sweep.
    async fn record_tick(&self, sub: &Subscription, cutoff: DateTime<Utc>) {
        if let Err(error) = self.schedule.record_interval_tick(&self.target, &sub.id, cutoff).await {
            debug!("Failed to record the interval tick of {}: {}", sub.id, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        interval::{IntervalNotificationDeps, IntervalNotificationOperation, IntervalTick},
        notifier_test_double::{ClaimRecordingStore, NoEntities, NoSubscriptions, entity_query, offline_engine, transport},
    };
    use andromeda_context_space::context_target::ContextTarget;
    use andromeda_ngsi_ld_entity::entity_state::EntityState;
    use andromeda_ngsi_ld_lexicon::time::rendering::instant_text;
    use andromeda_ngsi_ld_model::subscription::Subscription;
    use andromeda_subscription::notification_slot::{NotificationCadence, NotificationSlotGate};
    use andromeda_tenancy::tenant_ref::TenantRef;
    use chrono::{DateTime, TimeDelta, Utc};
    use sonic_rs::json;
    use std::sync::Arc;

    fn operation(store: &Arc<ClaimRecordingStore>) -> IntervalNotificationOperation {
        let entities = Arc::new(NoEntities);
        IntervalNotificationOperation::new(IntervalNotificationDeps {
            target: ContextTarget::Live,
            schedule: Arc::new(NoSubscriptions),
            accounting: Arc::<ClaimRecordingStore>::clone(store),
            entity_system_times: Arc::<NoEntities>::clone(&entities),
            entity_query: entity_query(entities),
            engine: offline_engine(),
            transport: transport(),
            tenant: TenantRef::UnnamedDefault,
        })
    }

    /// A periodic subscription on every Vehicle that expires at `expires_at`.
    fn periodic_expiring_at(expires_at: DateTime<Utc>) -> Subscription {
        sonic_rs::from_value(&json!({
            "id": "urn:ngsi-ld:Subscription:expiring",
            "type": "Subscription",
            "entities": [{"type": "https://example.org/Vehicle"}],
            "timeInterval": 1,
            "expiresAt": instant_text(expires_at),
            "notification": {"endpoint": {"uri": "http://subscriber.example.org/notify", "accept": "application/json"}},
            "status": "active",
            "createdAt": "2024-01-01T00:00:00Z",
            "modifiedAt": "2024-01-01T00:00:00Z"
        }))
        .expect("valid subscription")
    }

    fn vehicle() -> EntityState {
        let document = json!([{"@id": "urn:ngsi-ld:Vehicle:1", "@type": ["https://example.org/Vehicle"]}]);
        EntityState::from_slice(&sonic_rs::to_vec(&document).expect("JSON")).expect("a stored entity decodes")
    }

    /// Clause 5.8.1.4: no notification is sent once `expiresAt` is reached.
    /// The sweep found the subscription due at a cutoff before its expiry, but
    /// the notification would be generated after it, so no slot is claimed and
    /// nothing is sent.
    #[tokio::test]
    async fn a_tick_due_before_expires_at_and_generated_after_it_sends_nothing() {
        let expires_at = Utc::now() - TimeDelta::seconds(1);
        let cutoff = expires_at - TimeDelta::seconds(1);
        let store = Arc::new(ClaimRecordingStore::default());

        let prepared = operation(&store)
            .prepare_notification(&periodic_expiring_at(expires_at), vec![vehicle()], IntervalTick { cutoff, at: cutoff })
            .await;

        assert!(prepared.is_none(), "nothing is prepared to send");
        pretty_assertions::assert_eq!(store.claims(), Vec::new());
    }

    /// A tick generated before `expiresAt` claims its slot on the grid point
    /// the sweep found it due at.
    #[tokio::test]
    async fn a_tick_generated_before_expires_at_claims_its_slot_at_the_cutoff() {
        let cutoff = Utc::now() - TimeDelta::seconds(1);
        let subscription = periodic_expiring_at(Utc::now() + TimeDelta::hours(1));
        let store = Arc::new(ClaimRecordingStore::default());

        operation(&store)
            .prepare_notification(&subscription, vec![vehicle()], IntervalTick { cutoff, at: cutoff })
            .await;

        pretty_assertions::assert_eq!(
            store.claims(),
            vec![(subscription.id, NotificationSlotGate::at(cutoff, NotificationCadence::Periodic, None))]
        );
    }
}
