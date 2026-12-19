//! Entity, subscription, registration, Snapshot, Entity Map and posted-query
//! expiry sweeps, and the clause 5.13.1 cached-context invalidation pass.

use crate::{
    cached_context_invalidation::{CACHED_CONTEXT_INVALIDATION_INTERVAL, invalidate_once},
    event::registration_change_sink::QueuedRegistrationChangeSink,
    tenant_factory::{
        TenantFactoryConfig,
        assembly_invariant::AssemblyInvariant,
        background_pacer::BackgroundPacer,
        error::TenantAssemblyError,
        obligation_source::Obligation,
        services::ConstructedServices,
        storage::TenantStorage,
        tasks::{
            expiry_sweep::register_expiry_sweep,
            maintenance::{classify_entity_expiry_failure, classify_registration_expiry_failure, classify_subscription_expiry_failure},
            snapshot::register_snapshot_expiry,
        },
    },
};
use andromeda_context_registry::cached_context_invalidation::CachedContextInvalidation;
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::{
    EntityService,
    expiry::{EntityExpiryBatchSize, EntityExpiryOutcome, EntityExpirySweep},
    port::expiry::EntityExpirySource,
};
use andromeda_entity_map::{error::EntityMapError, expiry::EntityMapExpiry, store::expired_entity_maps::ExpiredEntityMaps};
use andromeda_posted_query::{error::PostedQueryError, expiry::PostedQueryExpiry, store::PostedQueryStore};
use andromeda_registration::{
    RegistrationChangeSink,
    expiry::RegistrationExpiry,
    registration_census::RegistrationCensus,
    removal_hook::RegistrationRemovalHook,
    store::expired_registrations::ExpiredRegistrations,
};
use andromeda_retry::schedule::BackoffSchedule;
use andromeda_subscription::{expiry::SubscriptionExpiry, lifecycle::SubscriptionService, variant::SubscriptionVariant};
use andromeda_task_runtime::{
    criticality::TaskCriticality,
    failure::{FailureClass, TaskFailure},
    periodic_trigger::{InitialExecution, MissedTickPolicy, PeriodicSchedule},
    registration::TaskRegistration,
    restart_policy::RestartPolicy,
    scheduled_task::ScheduledTask,
    shutdown_policy::ShutdownPolicy,
    supervisor::TaskSupervisor,
    task_name::TaskName,
};
use chrono::{DateTime, Utc};
use std::{convert::Infallible, sync::Arc, time::Duration};

/// Register every sweep that deletes a resource past its `expiresAt`, each
/// paced by `pacer` so a tenant nobody is using sweeps only when something is
/// due.
///
/// Each reads and deletes through the background stores, but for the
/// entities: an entity is deleted through the entity service every request
/// writes through, whose per-entity locks keep a sweep's delete and a
/// request's write to one entity apart, so only the candidates are read in the
/// background.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the configured sweep interval is
/// rejected, or when the supervisor refuses a registration.
pub(super) fn register_expiry_workers(
    supervisor: &TaskSupervisor,
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    services: &ConstructedServices,
    registration_changes: &QueuedRegistrationChangeSink,
    pacer: &Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    let interval = config.expiry.sweep_interval.duration();
    let shared_pacer = || Arc::clone(pacer);
    let tenant_services = &services.tenant_services;
    register_subscription_expiry(
        supervisor,
        shared_pacer(),
        "subscription-expiry",
        tenant_services.live_target.clone(),
        Arc::clone(&services.expiring_subscriptions.entity),
        interval,
    )?;
    register_subscription_expiry(
        supervisor,
        shared_pacer(),
        "csource-subscription-expiry",
        tenant_services.live_target.clone(),
        Arc::clone(&services.expiring_subscriptions.csource),
        interval,
    )?;
    register_registration_expiry(
        supervisor,
        shared_pacer(),
        Arc::clone(&storage.background.registrations) as Arc<dyn ExpiredRegistrations>,
        storage.registration_census.clone(),
        Arc::new(registration_changes.clone()),
        tenant_services
            .subscription_forwarding
            .as_ref()
            .map(|forwarding| Arc::clone(forwarding) as Arc<dyn RegistrationRemovalHook>),
        interval,
    )?;
    register_entity_expiry(
        supervisor,
        shared_pacer(),
        tenant_services.live_target.clone(),
        Arc::clone(&tenant_services.entities),
        Arc::clone(&storage.background.entity_ports.expiry),
        interval,
        EntityExpiryBatchSize::from(config.expiry.batch_size),
    )?;
    register_snapshot_expiry(supervisor, shared_pacer(), Arc::clone(&storage.background.snapshot_ports.lifetime), interval)?;
    register_entity_map_expiry(supervisor, shared_pacer(), Arc::clone(&storage.background.entity_map_ports.expired), interval)?;
    register_posted_query_expiry(supervisor, shared_pacer(), Arc::clone(&storage.background.posted_query_store), interval)?;
    // Clause 5.13.1: "Implementations shall periodically invalidate the "Cached"
    // @contexts." The obligation is the broker's and not the resolver's, so the
    // pass runs unconditionally as a supervised scheduled task, whether or not
    // a hit counter was attached.
    register_cached_context_invalidation(
        supervisor,
        shared_pacer(),
        Arc::clone(&storage.background.contexts) as Arc<dyn CachedContextInvalidation>,
    )
}

/// Register the clause 5.13.1 pass that reclaims lapsed cached `@contexts`.
///
/// It ticks every [`CACHED_CONTEXT_INVALIDATION_INTERVAL`] on its own clock,
/// so a broker that never writes another cache row still invalidates the rows
/// it holds, and a tick runs when the tenant's pacer finds a cached entry's
/// expiration due: the earliest expiration of a `"Cached"` entry is one of the
/// obligations it reads, so the pass runs on the first tick after an entry
/// lapses. A lapsed
/// row it has not reclaimed yet is never served in the meantime, because every
/// read passes over it; the pass logs and swallows a failure for the same
/// reason.
fn register_cached_context_invalidation(
    supervisor: &TaskSupervisor,
    pacer: Arc<BackgroundPacer>,
    store: Arc<dyn CachedContextInvalidation>,
) -> Result<(), TenantAssemblyError> {
    let schedule =
        PeriodicSchedule::new(CACHED_CONTEXT_INVALIDATION_INTERVAL, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("cached-context-invalidation").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(CACHED_CONTEXT_INVALIDATION_INTERVAL)),
        ShutdownPolicy::new(CACHED_CONTEXT_INVALIDATION_INTERVAL),
    );
    let task = ScheduledTask::new(registration, schedule, move |_execution| {
        let store = Arc::clone(&store);
        let pacer = Arc::clone(&pacer);
        async move {
            pacer
                .run(Obligation::CachedContextExpiry, async move {
                    invalidate_once(store.as_ref()).await;
                    Ok::<(), TaskFailure<Infallible>>(())
                })
                .await
        }
    });
    supervisor.register_scheduled(task).map_err(|error| AssemblyInvariant::from(error).into())
}

/// Register the entity expiry sweep: every `cadence`, starting at once, it
/// expires entities and purges attributes due by the tick's cutoff, at most
/// `expiry_batch_size` per pass. A missed tick is skipped, and a transient
/// failure is retried after one `cadence`.
fn register_entity_expiry(
    supervisor: &TaskSupervisor,
    pacer: Arc<BackgroundPacer>,
    target: ContextTarget,
    entity_policy: Arc<EntityService>,
    entity_expiry_source: Arc<dyn EntityExpirySource>,
    cadence: Duration,
    expiry_batch_size: EntityExpiryBatchSize,
) -> Result<(), TenantAssemblyError> {
    let schedule = PeriodicSchedule::new(cadence, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("entity-expiry").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(cadence)),
        ShutdownPolicy::new(cadence),
    );
    let sweep = Arc::new(EntityExpirySweep::new(target, entity_policy, entity_expiry_source, expiry_batch_size));
    let task = ScheduledTask::new(registration, schedule, move |execution| {
        let sweep = Arc::clone(&sweep);
        let pacer = Arc::clone(&pacer);
        async move {
            pacer
                .run(Obligation::EntityExpiry, async move {
                    let cutoff = DateTime::<Utc>::from(execution.cutoff());
                    let EntityExpiryOutcome {
                        expired_entities,
                        purged_attributes,
                    } = sweep.execute(cutoff).await.map_err(classify_entity_expiry_failure)?;
                    tracing::info!(expired_entities, purged_attributes, "entity expiry sweep completed");
                    Ok(())
                })
                .await
        }
    });
    supervisor.register_scheduled(task).map_err(|error| AssemblyInvariant::from(error).into())
}

/// Register one subscription variant as an independent scheduled policy operation.
fn register_subscription_expiry<V>(
    supervisor: &TaskSupervisor,
    pacer: Arc<BackgroundPacer>,
    task_name: &'static str,
    target: ContextTarget,
    policy: Arc<SubscriptionService<V>>,
    cadence: Duration,
) -> Result<(), TenantAssemblyError>
where
    V: SubscriptionVariant + 'static,
{
    let schedule = PeriodicSchedule::new(cadence, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from(task_name).map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(cadence)),
        ShutdownPolicy::new(cadence),
    );
    let expiry = Arc::new(SubscriptionExpiry::new(target, policy));
    let task = ScheduledTask::new(registration, schedule, move |execution| {
        let expiry = Arc::clone(&expiry);
        let pacer = Arc::clone(&pacer);
        async move {
            pacer
                .run(Obligation::SubscriptionExpiry, async move {
                    let cutoff = DateTime::<Utc>::from(execution.cutoff());
                    let outcome = expiry.execute(cutoff).await.map_err(classify_subscription_expiry_failure)?;
                    tracing::info!(expired = outcome.expired.len(), task = task_name, "subscription expiry completed");
                    Ok(())
                })
                .await
        }
    });
    supervisor.register_scheduled(task).map_err(|error| AssemblyInvariant::from(error).into())
}

/// Register semantic registration deletion as its own scheduled operation.
///
/// Clause 5.9.2.4: a registration with a future `expiresAt` is deleted when
/// that instant is reached. The sweep runs immediately at start-up and then
/// every `cadence` (`expiry.sweep_interval`, 30 s by default), deleting every
/// registration whose `expiresAt` is at or before the sweep's cutoff and
/// publishing the clause 5.11 `NoLongerMatching` change for each. A missed
/// tick is skipped rather than replayed, so the sweep never runs twice in one
/// cadence. Until the sweep reaches an expired row, the registration store's
/// reads already treat it as deleted.
fn register_registration_expiry(
    supervisor: &TaskSupervisor,
    pacer: Arc<BackgroundPacer>,
    expired: Arc<dyn ExpiredRegistrations>,
    census: RegistrationCensus,
    change_sink: Arc<dyn RegistrationChangeSink>,
    removal_hook: Option<Arc<dyn RegistrationRemovalHook>>,
    cadence: Duration,
) -> Result<(), TenantAssemblyError> {
    let schedule = PeriodicSchedule::new(cadence, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("registration-expiry").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(cadence)),
        ShutdownPolicy::new(cadence),
    );
    let expiry = Arc::new(RegistrationExpiry::new(expired, census, Some(change_sink), removal_hook));
    let task = ScheduledTask::new(registration, schedule, move |execution| {
        let expiry = Arc::clone(&expiry);
        let pacer = Arc::clone(&pacer);
        async move {
            pacer
                .run(Obligation::RegistrationExpiry, async move {
                    let cutoff = DateTime::<Utc>::from(execution.cutoff());
                    let outcome = expiry.execute(cutoff).await.map_err(classify_registration_expiry_failure)?;
                    tracing::info!(expired = outcome.expired.len(), "registration expiry completed");
                    Ok(())
                })
                .await
        }
    });
    supervisor.register_scheduled(task).map_err(|error| AssemblyInvariant::from(error).into())
}

/// Register the sweep that removes Entity Maps past their `expiresAt`
/// (clause 5.2.39); the maps are durable, so a stale one would otherwise stay
/// stored forever.
fn register_entity_map_expiry(
    supervisor: &TaskSupervisor,
    pacer: Arc<BackgroundPacer>,
    expired: Arc<dyn ExpiredEntityMaps>,
    cadence: Duration,
) -> Result<(), TenantAssemblyError> {
    let expiry = Arc::new(EntityMapExpiry::new(expired));
    register_expiry_sweep(supervisor, pacer, Obligation::EntityMapExpiry, "entity-map-expiry", cadence, move |cutoff| {
        let expiry = Arc::clone(&expiry);
        async move { expiry.execute(cutoff).await.map_err(classify_entity_map_failure) }
    })
}

/// Register the sweep that removes the posted queries past their expiry; a
/// page link naming one is refused from then on, and the read paths already
/// pass over it in the meantime.
fn register_posted_query_expiry(
    supervisor: &TaskSupervisor,
    pacer: Arc<BackgroundPacer>,
    store: Arc<dyn PostedQueryStore>,
    cadence: Duration,
) -> Result<(), TenantAssemblyError> {
    let expiry = Arc::new(PostedQueryExpiry::new(store));
    register_expiry_sweep(
        supervisor,
        pacer,
        Obligation::PostedQueryExpiry,
        "posted-query-expiry",
        cadence,
        move |cutoff| {
            let expiry = Arc::clone(&expiry);
            async move { expiry.execute(cutoff).await.map_err(classify_posted_query_failure) }
        },
    )
}

/// Classify an Entity Map expiry failure: store faults are transient, an
/// invariant breach is reported as one, and request-level errors are permanent.
const fn classify_entity_map_failure(error: EntityMapError) -> TaskFailure<EntityMapError> {
    let class = match &error {
        EntityMapError::Persistence(_) | EntityMapError::StoreSaturated | EntityMapError::StoreUnavailable => FailureClass::Transient,
        EntityMapError::Invariant(_) => FailureClass::InvariantViolation,
        EntityMapError::NotFound { .. } | EntityMapError::RequestChanged { .. } => FailureClass::Permanent,
    };
    TaskFailure::new(class, error)
}

/// Classify a posted-query expiry failure: store faults are transient, a value
/// the broker cannot represent is an invariant breach, and request-level
/// errors are permanent.
const fn classify_posted_query_failure(error: PostedQueryError) -> TaskFailure<PostedQueryError> {
    let class = match &error {
        PostedQueryError::Persistence(_) | PostedQueryError::StoreSaturated | PostedQueryError::StoreUnavailable => FailureClass::Transient,
        PostedQueryError::LifetimeOutOfRange | PostedQueryError::Unencodable(_) => FailureClass::InvariantViolation,
        PostedQueryError::NotFound { .. } | PostedQueryError::ContextChanged | PostedQueryError::Unresolvable(_) => FailureClass::Permanent,
    };
    TaskFailure::new(class, error)
}
