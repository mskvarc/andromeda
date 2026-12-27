//! The workers turning entity changes and elapsed intervals into clause 5.8
//! notifications.
//!
//! The background processor registered here, over the background stores, is
//! the transport of the drain delivering what the tenant database queued and
//! keeps the subscription cache loaded; under live delivery a second processor,
//! over the serving stores, evaluates each committed change.
//!
//! Clause 5.11 context source notifications are registered separately: they watch a
//! different change stream, carry registrations rather than entities, and
//! share nothing with these beyond the schedule helper.

use crate::{
    linked_forwarding::LinkedForwarding,
    tenant_factory::{
        TenantFactoryConfig,
        error::TenantAssemblyError,
        periodic_due::PeriodicSweep,
        storage::TenantStorage,
        tasks::{
            PeriodicSweepDrive,
            notification_delivery::{DeliveryDrainDrive, delivery_queue, register_notification_delivery},
            notification_events::{CacheReload, ChangeEvaluation, EntityNotificationStreams, EvaluationLimits, register_notification_processor},
            notification_schedule::{register_notification_schedule, register_periodic_wake},
            notification_worker_failure::ChangeChannel,
            periodic_evaluation::periodic_pass,
            queued_evaluation::QueuedEvaluation,
            subscription_cache_reconcile::register_subscription_cache_reconcile,
        },
        tenant_stores::TenantStores,
    },
};
use andromeda_configuration::schema::notifications::NotificationsConfig;
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_entity::{
    configured_policy::geometry_census_limits,
    query::{EntityQueryService, remote_linked::RemoteLinkedEntitySource},
};
use andromeda_extensions::enabled::EnabledExtensions;
use andromeda_federation::FederationService;
use andromeda_ngsi_ld_query::{
    filter::complexity::FilterComplexityLimits,
    geo::{admission::GeoQueryAdmission, near_distance_band::NearDistanceBand},
};
use andromeda_notification::{
    interval::{IntervalNotificationDeps, IntervalNotificationOperation},
    pending_change::PendingCommits,
    processor::{NotificationProcessor, NotificationProcessorDeps},
};
use andromeda_postgresql_context_store::subscription::repo::SubscriptionRepository;
use andromeda_subscription::{
    change::SubscriptionChange,
    store::{interval_schedule::IntervalSchedule, notification_accounting::NotificationAccounting, subscription_lookup::SubscriptionLookup},
};
use andromeda_task_runtime::{supervisor::TaskSupervisor, wake_trigger::wake_channel};
use std::sync::Arc;
use tokio::sync::broadcast;

/// Compose the query service one tenant's notifications resolve the Linked
/// Entities of their `join` with, change-driven and periodic alike, and a
/// periodic notification reads its candidates through, over `stores`, one of
/// the pools of `storage`.
///
/// A notification's join resolves Linked Entities exactly as a request's does,
/// and a periodic read is a query like a request's, so the service is
/// composed like the request-facing one. One forwarding service resolves the
/// Linked Entities this broker does not hold, for every query service of the
/// tenant.
pub(super) fn compose_notification_query(
    storage: &TenantStorage,
    stores: &TenantStores,
    forwarding: &Arc<FederationService>,
    config: &TenantFactoryConfig,
) -> Arc<EntityQueryService> {
    Arc::new(
        EntityQueryService::builder()
            .retrieved_entities(Arc::clone(&stores.entity_ports.retrieved_entities))
            .query_store(Arc::clone(&stores.entity_ports.query))
            .engine(stores.engine.clone())
            // The index is the tenant's one; a geo query's bounded step reads
            // through the pool the service runs on.
            .spatial(storage.spatial.through(Arc::clone(&stores.entity_ports.spatial_snapshots)))
            .tenant(storage.tenant.clone())
            // A notification's join resolves Linked Entities exactly as a request's
            // does, including the ones clause 4.5.23.1 places outside this broker.
            .remote_linked(Some(
                Arc::new(LinkedForwarding::new(Arc::clone(forwarding), storage.live_target.clone())) as Arc<dyn RemoteLinkedEntitySource>
            ))
            // A notification query compiles no geo-query: a subscription's `geoQ`
            // is read from its stored form, admitted once when it was written, so
            // neither a lower limit nor the band switched off since refuses a
            // stored subscription.
            .geo_admission(GeoQueryAdmission::new(
                geometry_census_limits(&config.request_limits),
                NearDistanceBand::Admitted,
            ))
            // A subscription's filters read under the broker's live mode.
            .language_targeting(EnabledExtensions::from(&config.extensions).language_targeting())
            // A subscription's `q` was held to the complexity limits when it
            // was written, so a limit lowered since refuses no stored one.
            .filter_complexity(FilterComplexityLimits::PARSED)
            .build(),
    )
}

/// Compose the notification policy operation one tenant evaluates its
/// subscriptions with, over `stores`, one of the pools of `storage`, and the
/// subscriptions `subscriptions` holds there.
pub(super) fn compose_notification_processor(
    storage: &TenantStorage,
    stores: &TenantStores,
    notification_query: Arc<EntityQueryService>,
    transport: &Arc<TransportDispatcher>,
    subscriptions: &Arc<SubscriptionRepository>,
    pending_commits: Arc<PendingCommits>,
) -> Arc<NotificationProcessor> {
    Arc::new(NotificationProcessor::new(NotificationProcessorDeps {
        live_target: storage.live_target.clone(),
        lookup: Arc::clone(subscriptions) as Arc<dyn SubscriptionLookup>,
        accounting: Arc::clone(subscriptions) as Arc<dyn NotificationAccounting>,
        entity_states: Arc::clone(&stores.entity_ports.states),
        entity_query: notification_query,
        engine: stores.engine.clone(),
        transport: Arc::clone(transport),
        tenant: storage.tenant.clone(),
        subscription_cache: Arc::clone(&storage.subscription_cache),
        pending_commits,
    }))
}

/// How one tenant's committed entity changes are evaluated: under live
/// delivery by a processor over the serving stores, beside the requests that
/// committed them, through `forwarding`, `transport` and the changes
/// `pending_commits` holds; under durable delivery not at all.
pub(super) fn change_evaluation(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    forwarding: &Arc<FederationService>,
    transport: &Arc<TransportDispatcher>,
    pending_commits: &Arc<PendingCommits>,
) -> ChangeEvaluation {
    if config.notifications.delivery.is_durable() {
        return ChangeEvaluation::Durable;
    }
    let subscriptions = Arc::new(storage.serving.subscription_repository());
    ChangeEvaluation::Live(compose_notification_processor(
        storage,
        &storage.serving,
        compose_notification_query(storage, &storage.serving, forwarding, config),
        transport,
        &subscriptions,
        Arc::clone(pending_commits),
    ))
}

/// Register the workers driving one tenant's clause 5.8 notification policy:
/// the resident processor, and the drain delivering the notifications queued
/// in the tenant's database.
///
/// The drain claims from the queue the tenant's database holds, over the
/// background stores of `storage`.
///
/// Committed entity changes are evaluated as `evaluation` says: under live
/// delivery each notification is sent at once. Under durable delivery the
/// committer records every notification in the commit that raised it (the
/// entity services' notification write configuration) and no change is
/// evaluated here. Under either mode `processor`, over the background stores,
/// releases what Subscription changes superseded in the cache and is the
/// drain's transport, re-evaluating and sending each queued delivery the drain
/// claims; the cache is read again through the serving stores. The drain
/// itself runs under either mode, for deliveries already queued.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the delivery configuration is rejected
/// or when the supervisor refuses a registration.
pub(super) fn register_notification_workers(
    supervisor: &TaskSupervisor,
    storage: &TenantStorage,
    config: &NotificationsConfig,
    processor: Arc<NotificationProcessor>,
    evaluation: ChangeEvaluation,
    streams: EntityNotificationStreams,
    drive: DeliveryDrainDrive,
) -> Result<(), TenantAssemblyError> {
    register_notification_processor(
        supervisor,
        streams,
        Arc::clone(&processor),
        CacheReload {
            cache: Arc::clone(&storage.subscription_cache),
            target: storage.live_target.clone(),
            lookup: Arc::new(storage.serving.subscription_repository()),
            built: storage.subscription_cache_built,
        },
        evaluation,
        EvaluationLimits {
            lanes: config.evaluation.max_concurrent_changes,
            drain_timeout: config.evaluation.drain_timeout(),
        },
    )?;
    register_subscription_cache_reconcile(supervisor, Arc::clone(&processor))?;
    let transport = Arc::new(QueuedEvaluation(processor));
    register_notification_delivery(supervisor, delivery_queue(&storage.background), &config.delivery, transport, drive)
}

/// What the periodic sweep reads and delivers through beside the tenant's
/// storage.
pub(super) struct IntervalDelivery {
    /// The tenant's entity subscriptions.
    pub(super) subscriptions: Arc<SubscriptionRepository>,
    /// The query service the sweep resolves `join` Linked Entities with.
    pub(super) notification_query: Arc<EntityQueryService>,
    /// The dispatcher every worker delivers through.
    pub(super) transport: Arc<TransportDispatcher>,
}

/// Register the sweep delivering one tenant's `timeInterval` entity
/// subscriptions.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the supervisor refuses the registration.
pub(super) fn register_interval_notification(
    supervisor: &TaskSupervisor,
    storage: &TenantStorage,
    delivery: IntervalDelivery,
    subscription_changes: broadcast::Sender<SubscriptionChange>,
    drive: PeriodicSweepDrive,
) -> Result<(), TenantAssemblyError> {
    let operation = Arc::new(IntervalNotificationOperation::new(IntervalNotificationDeps {
        target: storage.live_target.clone(),
        schedule: Arc::clone(&delivery.subscriptions) as Arc<dyn IntervalSchedule>,
        accounting: delivery.subscriptions,
        entity_system_times: Arc::clone(&storage.background.entity_ports.system_times),
        entity_query: delivery.notification_query,
        engine: storage.background.engine.clone(),
        transport: delivery.transport,
        tenant: storage.tenant.clone(),
    }));
    let (interval_wake, receiver) = wake_channel();
    let rerun = interval_wake.clone();
    register_periodic_wake(
        supervisor,
        "notification-interval-wake",
        interval_wake,
        ChangeChannel::Subscription,
        subscription_changes,
    )?;
    let PeriodicSweepDrive { pacing, evaluations } = drive;
    let pacer = Arc::clone(&pacing.pacer);
    register_notification_schedule(supervisor, "notification-interval", PeriodicSweep::Entity, receiver, pacing, move |cutoff| {
        let operation = Arc::clone(&operation);
        let evaluations = evaluations.clone();
        let rerun = rerun.clone();
        let pacer = Arc::clone(&pacer);
        async move {
            periodic_pass(
                &operation,
                &evaluations,
                &move || {
                    let _ = rerun.wake();
                },
                &pacer,
                cutoff,
            )
            .await
        }
    })
}
