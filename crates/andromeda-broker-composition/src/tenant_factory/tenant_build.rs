//! Building every service, repository and worker one tenant needs.
//!
//! Private to the factory: it is the factory's whole implementation, and the
//! route table has no business calling it.

use crate::{
    tenant_factory::{
        TenantFactoryConfig,
        background_pacer::BackgroundPacer,
        commit_consequence::RuntimeCommitConsequencePublisher,
        database_open::TenantDatabaseAccess,
        error::TenantAssemblyError,
        obligation_source::{ObligationSource, TenantObligations},
        open_record::TenantOpening,
        periodic_due::PeriodicDue,
        runtime::BrokerTenantRuntime,
        services::{TenantServiceCollaborators, construct_services},
        spatial::indexed_commits,
        storage::{TenantStorage, initialize_storage},
        tasks::{
            PeriodicPacing,
            TenantSignals,
            TenantTaskChannels,
            history_schedule,
            snapshot_delivery_signal,
            snapshot_preparation_start::register_snapshot_preparation_slots,
            spatial_maintenance::spatial_catch_up_signal,
            supervise_tasks,
        },
        temporal_history::compose_temporal_history,
        tenant_pools::TenantPools,
        tenant_stores::TenantStores,
        transport::construct_dispatcher,
    },
    tenant_services::TenantServices,
};
use andromeda_context_commit::{commit_consequence_publisher::CommitConsequencePublisher, committer::ContextCommitter};
use andromeda_postgresql_atomic_write::{committer::PostgresAtomicCommitter, history_mode::TemporalHistoryCommitMode};
use andromeda_postgresql_context_store::subscription_forwarding::repo::SubscriptionForwardingRepository;
use andromeda_subscription_forwarding::{mapping::ForwardedSubscriptionRouter, receiver::ReceiverEndpoint, redirect_ledger::RedirectLedger};
use andromeda_task_runtime::{supervisor::TaskSupervisor, wake_trigger::wake_channel};
use andromeda_tenancy::tenant_ref::TenantRef;
use std::sync::Arc;

/// The commit ports of one tenant, one over each of its pools.
///
/// Both write the same rows the same way and wake the same consequence
/// drains, and both keep the tenant's one spatial index exact.
pub(super) struct TenantCommitters {
    /// The commit port request serving writes through.
    pub(super) serving: Arc<dyn ContextCommitter>,
    /// The commit port background work writes through.
    pub(super) background: Arc<dyn ContextCommitter>,
}

/// Build every service, repository and worker one tenant needs.
pub(super) async fn build_tenant_services(
    config: &TenantFactoryConfig,
    access: &TenantDatabaseAccess<'_>,
    tenant: &TenantRef,
    task_supervisor: TaskSupervisor,
    subscription_router: &Arc<dyn ForwardedSubscriptionRouter>,
) -> Result<(TenantServices, BrokerTenantRuntime), TenantAssemblyError> {
    let signals = TenantSignals::new(config.notifications.evaluation.max_queued_changes);
    // The spatial catch-up drain's wake channel is created before the index it
    // serves, which holds its handle from the seed on.
    let (spatial_catch_up_wake, spatial_catch_up_receiver) = wake_channel();
    let storage = initialize_storage(config, access, tenant, spatial_catch_up_signal(spatial_catch_up_wake)).await?;
    let opening = storage.opening;
    // One pacer for every background pass the tenant runs, created before the
    // first of them is registered, so one obligation read decides for all of
    // them while the tenant is quiet.
    let obligations: Arc<dyn ObligationSource> = Arc::new(TenantObligations::new(
        &storage.background.pool,
        config.receiver.clone(),
        history_schedule(&config.temporal.storage)?,
        opening.columnstore(),
    ));
    let pacer = BackgroundPacer::new(config.expiry.sweep_interval.duration(), obligations);
    // The wake probe's reading is the pacer's first verdict, so a tenant woken
    // for its due work reads its obligations once.
    let pacer = Arc::new(match access.reading {
        Some(reading) => pacer.seeded(reading.obligations, reading.read_at, reading.read_at_wall),
        None => pacer,
    });
    let periodic_due = Arc::new(PeriodicDue::default());
    let temporal = compose_temporal_history(
        &storage,
        &config.temporal.history,
        config.request_limits.timeout.duration(),
        &task_supervisor,
        &pacer,
    )?;
    // The consequence drains' wake channels are created here, before the drains
    // are registered, so the committer can hold their wake handles while the
    // drains are still being assembled; a commit that races assembly and wakes
    // through a retained handle is not lost, and the drain reads it on its first
    // pass. The receivers are handed to registration below. The
    // notification-delivery drain runs under either delivery mode, for the
    // deliveries the tenant database already queues; only a durable commit
    // queues new ones, so only a durable committer holds its wake handle.
    let (side_effect_wake, side_effect_receiver) = wake_channel();
    let (notification_wake, notification_receiver) = wake_channel();
    let committed_notification_wake = config.notifications.delivery.is_durable().then_some(notification_wake);
    // The Snapshot status-delivery drain's wake channel follows the same
    // pattern: created before the service and drain exist so the create-time and
    // update paths can hold a wake handle while the drain is still assembling. A
    // wake raised before the drain's first read is retained by the one-slot
    // channel, so a Snapshot created the instant a tenant loads is not left to
    // the drain's idle fallback.
    let (snapshot_status_wake, snapshot_status_receiver) = wake_channel();
    let snapshot_delivery_signal = snapshot_delivery_signal(snapshot_status_wake.clone());
    let snapshot_preparation_slots = register_snapshot_preparation_slots(&task_supervisor, config.snapshot.preparation.max_concurrent)?;
    let consequence_publisher: Arc<dyn CommitConsequencePublisher> =
        Arc::new(RuntimeCommitConsequencePublisher::new(committed_notification_wake, side_effect_wake));
    let committers = TenantCommitters {
        serving: committer(config, &storage, &storage.serving, temporal.serving_history, &consequence_publisher)?,
        background: committer(config, &storage, &storage.background, temporal.background_history, &consequence_publisher)?,
    };
    let dispatcher = construct_dispatcher(&config.notifications.delivery, config.link_field)?;
    let services = construct_services(
        config,
        &storage,
        &signals,
        &dispatcher,
        &temporal.ports,
        TenantServiceCollaborators {
            writes: &committers.serving,
            subscription_router,
            snapshot_delivery_signal,
            snapshot_preparation_slots,
        },
    )?;
    // Before the tenant serves a request, so every companion and copy placed
    // before a change of receiver owes the new one and none placed after it does.
    if let Some(receiver) = &config.receiver {
        adopt_receiver(&storage.background, receiver).await?;
    }
    let channels = TenantTaskChannels {
        signals,
        notification_wake: notification_receiver,
        side_effect_wake: side_effect_receiver,
        snapshot_status_wake,
        snapshot_status_receiver,
        spatial_catch_up_wake: spatial_catch_up_receiver,
        pacer: Arc::clone(&pacer),
        periodic: PeriodicPacing {
            ceiling: config.notifications.periodic.max_poll_interval.duration(),
            pacer: Arc::clone(&pacer),
            due: Arc::clone(&periodic_due),
        },
    };
    // Before the tasks start, so the record's read never runs beside the
    // tenant's first background passes.
    match opening {
        TenantOpening::Verified(_) => {}
        TenantOpening::Checked(columnstore) => {
            access.open_record.record_checked_open(access.name, &storage.background.pool, columnstore).await;
        }
    }
    let supervision = supervise_tasks(config, &storage, &services, &committers.background, &dispatcher, task_supervisor, channels)?;
    let pools = TenantPools {
        serving: storage.serving.pool.clone(),
        planned_sessions: storage.planned_sessions,
        background: storage.background.pool.clone(),
    };
    Ok((
        services.tenant_services,
        BrokerTenantRuntime::new(storage.hit_flush, supervision, dispatcher, pools, pacer, periodic_due),
    ))
}

/// The commit port over `stores`, one of the pools of `storage`, recording
/// history as `history_mode` says.
///
/// Every write path reaches the `current_attributes` rows through this complete
/// atomic commit implementation, which writes them in the transaction that
/// mutates the entity.
///
/// # Errors
///
/// Returns [`TenantAssemblyError::Invariant`] when the core `location` term is
/// not a well-formed attribute name.
fn committer(
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    stores: &TenantStores,
    history_mode: TemporalHistoryCommitMode,
    consequence_publisher: &Arc<dyn CommitConsequencePublisher>,
) -> Result<Arc<dyn ContextCommitter>, TenantAssemblyError> {
    let writes: Arc<dyn ContextCommitter> = Arc::new(PostgresAtomicCommitter::new(
        &stores.pool,
        history_mode,
        config.temporal.history.core_writes,
        Arc::clone(&stores.attribute_names),
        Arc::clone(&stores.entity_type_names),
        Arc::clone(consequence_publisher),
        storage.registration_census.clone(),
    ));
    indexed_commits(writes, &storage.spatial, &storage.tenant)
}

/// Adopt `receiver` as the one the tenant's companions and copies name, over
/// the background stores.
///
/// The adoption touches the redirect ledger alone and takes no lifecycle step
/// of a subscription, so it needs nothing of the forwarding service.
///
/// # Errors
///
/// Returns [`TenantAssemblyError::ReceiverAdoption`] when the ledger cannot
/// record the receiver.
async fn adopt_receiver(background: &TenantStores, receiver: &ReceiverEndpoint) -> Result<(), TenantAssemblyError> {
    Ok(SubscriptionForwardingRepository::new(&background.pool).adopt_receiver(receiver).await?)
}
