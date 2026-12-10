//! Construction and supervision of one tenant's background tasks.

mod abandoned_drain;
mod columnstore_conversion;
mod context_hit_flush;
mod csource_notification;
mod discovery_census;
mod entity_notification;
mod expiry;
mod expiry_sweep;
mod maintenance;
mod mqtt_health_probe;
mod notification_delivery;
mod notification_events;
mod notification_schedule;
mod notification_worker_failure;
mod periodic_evaluation;
mod placement_resumption;
mod pool_gauges;
mod retention;
mod snapshot;
pub(super) mod snapshot_preparation_start;
pub(super) mod spatial_maintenance;
mod subscription_cache_reconcile;
mod table_size_gauges;
mod temporal_retention;
mod temporal_sweep_failure;
mod tenant_slots;

use crate::{
    event::{entity_change_sink::QueuedEntityChangeSink, registration_change_sink::QueuedRegistrationChangeSink},
    tenant_factory::{
        TenantFactoryConfig,
        assembly_invariant::AssemblyInvariant,
        background_pacer::BackgroundPacer,
        error::TenantAssemblyError,
        periodic_due::PeriodicDue,
        services::ConstructedServices,
        storage::TenantStorage,
        tasks::{
            columnstore_conversion::register_columnstore_conversion,
            context_hit_flush::register_context_hit_flush,
            csource_notification::{CsourceNotificationStreams, register_csource_notification_workers},
            discovery_census::register_discovery_census_fold,
            entity_notification::{
                IntervalDelivery,
                change_evaluation,
                compose_notification_processor,
                compose_notification_query,
                register_interval_notification,
                register_notification_workers,
            },
            expiry::register_expiry_workers,
            maintenance::register_entity_side_effects,
            mqtt_health_probe::register_mqtt_health_probe,
            notification_delivery::DeliveryDrainDrive,
            notification_events::EntityNotificationStreams,
            periodic_evaluation::register_periodic_evaluations,
            placement_resumption::register_placement_resumption,
            pool_gauges::register_pool_gauges,
            snapshot::{PreparationRecovery, SnapshotStatusWake, register_snapshot_workers},
            spatial_maintenance::register_spatial_workers,
            table_size_gauges::register_table_size_gauges,
            temporal_retention::register_temporal_retention,
        },
    },
};
use andromeda_configuration::schema::temporal::storage::TemporalStorageConfig;
use andromeda_context_commit::{committer::ContextCommitter, subscription_key::SubscriptionKey};
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_ngsi_ld_model::notification::CsrChangeEvent;
use andromeda_notification::pending_change::{PendingChange, PendingCommits};
use andromeda_postgresql_temporal_store::{history_due::HistorySchedule, repo::TemporalRepository};
use andromeda_snapshot::status_delivery_signal::StatusDeliverySignal;
use andromeda_subscription::{
    change::{CsourceSubscriptionChange, SubscriptionChange},
    store::SubscriptionStore,
};
use andromeda_task_runtime::{
    detached_work::DetachedWork,
    keyed_slots::KeyedSlots,
    supervisor::TaskSupervisor,
    wake_trigger::{DrainWakeReceiver, WakeHandle},
};
use andromeda_temporal::storage_policy::TemporalStoragePolicy;
use std::{num::NonZeroUsize, sync::Arc, time::Duration};
use tokio::sync::{Mutex, broadcast, mpsc};

/// Committed registration changes queued for context source notification
/// evaluation before a further write waits for room.
const REGISTRATION_QUEUE_CAPACITY: NonZeroUsize = NonZeroUsize::MIN.saturating_add(1023);

/// Change channels shared by tenant services and their workers.
pub(super) struct TenantSignals {
    /// Where committed entity changes queue for live notification evaluation.
    pub(super) entity: QueuedEntityChangeSink,
    /// The queue's one reader, held across restarts of the notification worker
    /// so a change queued while it restarts is still evaluated.
    pub(super) entity_receiver: Arc<Mutex<mpsc::Receiver<PendingChange>>>,
    /// Entity Subscription lifecycle changes, keeping the notification
    /// workers' evaluated set current; capacity 1024, and a lagging receiver
    /// reloads its cache.
    pub(super) subscription: broadcast::Sender<SubscriptionChange>,
    /// Where committed registration changes queue for context source
    /// notification evaluation.
    pub(super) registration: QueuedRegistrationChangeSink,
    /// The registration queue's one reader, held across restarts of the
    /// context source notification worker so a change queued while it
    /// restarts is still evaluated.
    pub(super) registration_receiver: Arc<Mutex<mpsc::Receiver<CsrChangeEvent>>>,
    /// Context Source Registration Subscription lifecycle changes for the
    /// context source notification workers; capacity 1024.
    pub(super) csource_subscription: broadcast::Sender<CsourceSubscriptionChange>,
}

impl TenantSignals {
    /// Open bounded change channels for a tenant, queueing up to
    /// `entity_capacity` committed entity changes for live evaluation.
    pub(super) fn new(entity_capacity: NonZeroUsize) -> TenantSignals {
        let (entity, entity_receiver) = mpsc::channel(entity_capacity.get());
        let entity = QueuedEntityChangeSink::new(entity, Arc::new(PendingCommits::default()));
        let (subscription, _) = broadcast::channel(1024);
        let (registration, registration_receiver) = mpsc::channel(REGISTRATION_QUEUE_CAPACITY.get());
        let registration = QueuedRegistrationChangeSink::new(registration);
        let (csource_subscription, _) = broadcast::channel(1024);
        TenantSignals {
            entity,
            entity_receiver: Arc::new(Mutex::new(entity_receiver)),
            subscription,
            registration,
            registration_receiver: Arc::new(Mutex::new(registration_receiver)),
            csource_subscription,
        }
    }
}

/// Handles needed to stop the complete tenant worker set.
pub(super) struct TaskSupervision {
    /// The tasks finishing the hand-off of committed changes to notification
    /// evaluation, which the runtime waits for after its tasks stop.
    pub(super) handoffs: Vec<DetachedWork>,
    /// The committed changes handed to live evaluation and not yet evaluated,
    /// which the runtime cache reads to spare a tenant with a backlog.
    pub(super) commits: Arc<PendingCommits>,
    /// Supervisor of the tenant's registered tasks, shut down first.
    pub(super) task_supervisor: TaskSupervisor,
}

impl TaskSupervision {
    /// Gather what stops the tenant's tasks with the sinks they read from.
    fn new(task_supervisor: TaskSupervisor, entity: &QueuedEntityChangeSink, registration: &QueuedRegistrationChangeSink) -> TaskSupervision {
        TaskSupervision {
            handoffs: vec![entity.handoffs().clone(), registration.handoffs().clone()],
            commits: Arc::clone(entity.commits()),
            task_supervisor,
        }
    }
}

/// The change signals and consequence-drain wake receivers a tenant's tasks
/// consume, bundled so supervision takes one input rather than several.
pub(super) struct TenantTaskChannels {
    /// The entity, subscription and registration change streams.
    pub(super) signals: TenantSignals,
    /// The notification-delivery drain's wake receiver.
    pub(super) notification_wake: DrainWakeReceiver,
    /// The entity side-effect drain's wake receiver.
    pub(super) side_effect_wake: DrainWakeReceiver,
    /// The Snapshot status-delivery drain's wake handle, shared with the
    /// scheduled preparation sweep and the create-time preparation path.
    pub(super) snapshot_status_wake: WakeHandle,
    /// The Snapshot status-delivery drain's wake receiver.
    pub(super) snapshot_status_receiver: DrainWakeReceiver,
    /// The spatial catch-up drain's wake receiver, whose handle the tenant's
    /// watermark holds.
    pub(super) spatial_catch_up_wake: DrainWakeReceiver,
    /// Decides when the tenant's background passes run; every task consults
    /// the one pacer, so one obligation read serves them all.
    pub(super) pacer: Arc<BackgroundPacer>,
    /// How the periodic notification sweeps are paced, and where they
    /// publish when they are next due.
    pub(super) periodic: PeriodicPacing,
}

/// How one tenant's periodic sweeps are paced, and where each publishes the
/// instant it is next due.
#[derive(Clone)]
pub(super) struct PeriodicPacing {
    /// The longest a sweep sleeps with nothing waking it.
    pub(super) ceiling: Duration,
    /// The tenant's one pacer, which every background pass consults.
    pub(super) pacer: Arc<BackgroundPacer>,
    /// Where each sweep publishes its next due instant for the runtime cache.
    pub(super) due: Arc<PeriodicDue>,
}

/// What one periodic sweep runs on: its pacing, and the tenant's evaluation
/// slots it hands each due Subscription's evaluation to.
#[derive(Clone)]
pub(super) struct PeriodicSweepDrive {
    /// How the sweep is paced and where it publishes its next due instant.
    pub(super) pacing: PeriodicPacing,
    /// The slots shared by both sweeps of the tenant.
    pub(super) evaluations: KeyedSlots<SubscriptionKey>,
}

/// Build the delivery signal the Snapshot service raises after enqueuing status
/// notifications outside the scheduled preparation sweep, wrapping a clone of the
/// status-delivery drain's wake handle.
pub(super) fn snapshot_delivery_signal(wake: WakeHandle) -> Arc<dyn StatusDeliverySignal> {
    Arc::new(snapshot::StatusDeliveryWaker::new(wake))
}

/// Spawn every background worker owned by a tenant.
///
/// Every worker reaches the database through the background stores, and
/// `writes`, the background commit port; the live evaluation of committed
/// changes runs over the serving stores beside the requests that committed
/// them.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when a worker's configuration is out of
/// range or the supervisor refuses one of the registrations.
pub(super) fn supervise_tasks(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    services: &ConstructedServices,
    writes: &Arc<dyn ContextCommitter>,
    transport: &Arc<TransportDispatcher>,
    task_supervisor: TaskSupervisor,
    channels: TenantTaskChannels,
) -> Result<TaskSupervision, TenantAssemblyError> {
    let TenantTaskChannels {
        signals,
        notification_wake,
        side_effect_wake,
        snapshot_status_wake,
        snapshot_status_receiver,
        spatial_catch_up_wake,
        pacer,
        periodic,
    } = channels;
    let TenantSignals {
        entity,
        entity_receiver,
        subscription,
        registration,
        registration_receiver,
        csource_subscription,
    } = signals;
    register_storage_upkeep(&task_supervisor, config, storage, spatial_catch_up_wake, &pacer)?;
    register_entity_side_effects(&task_supervisor, config, storage, writes, &entity, side_effect_wake, Arc::clone(&pacer))?;
    register_mqtt_health_probe(&task_supervisor, &storage.tenant, transport)?;
    let entity_subscriptions = Arc::new(storage.background.subscription_repository()) as Arc<dyn SubscriptionStore>;
    let csource_subscriptions = Arc::new(storage.background.csource_subscription_repository()) as Arc<dyn SubscriptionStore>;
    let notification_query = compose_notification_query(storage, &storage.background, &services.tenant_services.forwarding, config);
    let notification_processor = compose_notification_processor(
        storage,
        &storage.background,
        Arc::clone(&notification_query),
        transport,
        &entity_subscriptions,
        Arc::clone(entity.commits()),
    );
    let interval_subscription_changes = subscription.clone();
    register_notification_workers(
        &task_supervisor,
        storage,
        &config.notifications,
        notification_processor,
        change_evaluation(config, storage, &services.tenant_services.forwarding, transport, entity.commits()),
        EntityNotificationStreams {
            entity_changes: entity_receiver,
            handoffs: entity.handoffs().clone(),
            commits: Arc::clone(entity.commits()),
            subscription_changes: subscription,
        },
        DeliveryDrainDrive {
            wake: notification_wake,
            pacer: Arc::clone(&pacer),
        },
    )?;
    register_expiry_workers(&task_supervisor, config, storage, services, &registration, &pacer)?;
    register_context_hit_flush(&task_supervisor, storage.hit_flush.as_ref())?;
    if let Some(forwarding) = &services.tenant_services.subscription_forwarding {
        register_placement_resumption(&task_supervisor, Arc::clone(&pacer), Arc::clone(forwarding))?;
    }
    let periodic = PeriodicSweepDrive {
        pacing: periodic,
        evaluations: register_periodic_evaluations(&task_supervisor)?,
    };
    register_interval_notification(
        &task_supervisor,
        storage,
        IntervalDelivery {
            subscriptions: entity_subscriptions,
            notification_query,
            transport: Arc::clone(transport),
        },
        interval_subscription_changes,
        periodic.clone(),
    )?;
    register_csource_notification_workers(
        &task_supervisor,
        storage,
        transport,
        csource_subscriptions,
        CsourceNotificationStreams {
            registrations: registration_receiver,
            handoffs: registration.handoffs().clone(),
            subscriptions: csource_subscription,
            drain_timeout: config.notifications.evaluation.drain_timeout(),
        },
        periodic,
    )?;
    register_snapshot_workers(
        &task_supervisor,
        &storage.background.pool,
        PreparationRecovery {
            preparation: Arc::clone(&services.snapshot_preparation),
            cadence: config.snapshot.preparation.recovery_interval.duration(),
            pacer,
        },
        transport,
        &config.notifications.delivery,
        SnapshotStatusWake {
            sweep_wake: snapshot_status_wake,
            receiver: snapshot_status_receiver,
        },
    )?;
    Ok(TaskSupervision::new(task_supervisor, &entity, &registration))
}

/// Register the tasks that observe the tenant's storage and keep what is
/// derived from it current: the pool and table-size gauges, the
/// discovery census fold, the history sweeps and the spatial index's upkeep.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when a task's configuration is out of range
/// or the supervisor refuses one of the registrations.
fn register_storage_upkeep(
    supervisor: &TaskSupervisor,
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    spatial_catch_up_wake: DrainWakeReceiver,
    pacer: &Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    register_pool_gauges(
        supervisor,
        storage.serving.pool.clone(),
        storage.planned_sessions.clone(),
        storage.background.pool.clone(),
        &storage.tenant,
    )?;
    register_table_size_gauges(supervisor, Arc::clone(pacer), storage.background.pool.clone(), &storage.tenant)?;
    register_discovery_census_fold(supervisor, Arc::clone(pacer), storage.background.pool.clone())?;
    register_history_sweeps(supervisor, &storage.background.temporal_repo, &config.temporal.storage, pacer)?;
    register_spatial_workers(supervisor, config, storage, spatial_catch_up_wake, Arc::clone(pacer))
}

/// The horizons the history sweeps act on, as `storage` names them.
///
/// # Errors
///
/// Returns [`TenantAssemblyError::Invariant`] when `storage` names no usable
/// horizon, which configuration validation refuses first.
pub(super) fn history_schedule(storage: &TemporalStorageConfig) -> Result<HistorySchedule, TenantAssemblyError> {
    Ok(HistorySchedule::try_from(&TemporalStoragePolicy::try_from(storage).map_err(AssemblyInvariant::from)?).map_err(AssemblyInvariant::from)?)
}

/// Register the history sweeps, conversion and retention, under the horizons
/// `storage` names, each run when `pacer` finds its chunks due.
///
/// # Errors
///
/// Returns [`TenantAssemblyError::Invariant`] when `storage` names no usable
/// horizon or cadence, or when the supervisor refuses a task.
fn register_history_sweeps(
    supervisor: &TaskSupervisor,
    repository: &Arc<TemporalRepository>,
    storage: &TemporalStorageConfig,
    pacer: &Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    let history = history_schedule(storage)?;
    register_temporal_retention(supervisor, Arc::clone(repository), history.retention, &storage.retention, Arc::clone(pacer))?;
    register_columnstore_conversion(supervisor, Arc::clone(repository), history.columnstore, &storage.columnstore, Arc::clone(pacer))
}

#[cfg(test)]
mod tests {
    use andromeda_notification::pending_change::PendingChange;

    /// `notifications.live_change_capacity` prices a slot of the live change
    /// channel at under half a kilobyte, allocated up front for every slot of
    /// every cached tenant runtime; an event that outgrows the price makes the
    /// documented memory cost a lie.
    #[test]
    fn a_live_change_slot_stays_within_its_documented_price() {
        assert!(size_of::<PendingChange>() <= 448, "a held change event is {} bytes", size_of::<PendingChange>());
    }
}
