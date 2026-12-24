//! Registration of the operator temporal-retention sweep.
//!
//! Retention ages temporal storage out on a cadence the operator chooses. It is
//! not an NGSI-LD operation: the specification defines deletion of a Temporal
//! Evolution (clause 5.6.16), while
//! a dropped retention chunk is storage the operator decided not to keep and
//! raises nothing. The task is therefore registered only once a horizon has been
//! configured, and no broker runs it by default.
//!
//! The first tick comes when the tenant opens. A tenant the wake loop loaded
//! for history past the horizon stays loaded only briefly, and a tenant used
//! in short bursts may never stay a full interval, so a first tick one
//! interval later would never sweep either. A tick sweeps when the tenant's
//! pacer finds a chunk past the horizon, or the tenant changed since the last
//! sweep: a write leaves the rows retention also ages out beside the chunks,
//! and a tenant loaded for other work owes no sweep before its history is
//! due.

use crate::tenant_factory::{
    assembly_invariant::AssemblyInvariant,
    background_pacer::BackgroundPacer,
    error::TenantAssemblyError,
    obligation_source::Obligation,
    tasks::temporal_sweep_failure::classify_sweep_failure,
};
use andromeda_configuration::schema::temporal::storage::RetentionConfig;
use andromeda_postgresql_temporal_store::{
    repo::TemporalRepository,
    retention_sweep::{TemporalRetention, TemporalRetentionOutcome},
};
use andromeda_retry::schedule::BackoffSchedule;
use andromeda_task_runtime::{
    criticality::TaskCriticality,
    periodic_trigger::{InitialExecution, MissedTickPolicy, PeriodicSchedule},
    registration::TaskRegistration,
    restart_policy::RestartPolicy,
    scheduled_task::ScheduledTask,
    shutdown_policy::ShutdownPolicy,
    supervisor::TaskSupervisor,
    task_name::TaskName,
};
use chrono::Utc;
use std::sync::Arc;

/// Register the retention sweep when the operator has enabled retention.
///
/// Returns without registering anything while retention is disabled, which is
/// how a broker behaves unless retention is turned on.
///
/// # Errors
///
/// Returns [`TenantAssemblyError::Invariant`] when the configured cadence
/// names no usable schedule, or when the supervisor refuses the task.
pub(super) fn register_temporal_retention(
    supervisor: &TaskSupervisor,
    repository: Arc<TemporalRepository>,
    retention: TemporalRetention,
    config: &RetentionConfig,
    pacer: Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    if retention == TemporalRetention::Disabled {
        return Ok(());
    }
    let cadence = config.sweep_interval.duration();
    let schedule = PeriodicSchedule::new(cadence, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("temporal-retention").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(cadence)),
        ShutdownPolicy::new(cadence),
    );
    let observed = Arc::new(pacer.written_observation());
    let task = ScheduledTask::new(registration, schedule, move |_execution| {
        let repository = Arc::clone(&repository);
        let pacer = Arc::clone(&pacer);
        let observed = Arc::clone(&observed);
        async move {
            pacer
                .run_when_due_or_written(
                    Obligation::HistoryRetention,
                    &observed,
                    Box::pin(async move {
                        let outcome = repository.sweep_retention(retention, Utc::now()).await.map_err(classify_sweep_failure)?;
                        match outcome {
                            TemporalRetentionOutcome::Disabled => Ok(()),
                            TemporalRetentionOutcome::Swept(sweep) => {
                                tracing::info!(
                                    cutoff = %sweep.cutoff,
                                    attribute_history_chunks = sweep.attribute_history_chunks,
                                    stream_buckets = sweep.stream_buckets,
                                    scope_events = sweep.scope_events,
                                    streams = sweep.streams,
                                    narrowed_shape_masks = sweep.narrowed_shape_masks,
                                    vacated_evolutions = sweep.vacated_evolutions,
                                    released_claims = sweep.released_claims,
                                    "temporal retention swept storage older than the configured horizon"
                                );
                                Ok(())
                            }
                        }
                    }),
                )
                .await
        }
    });
    supervisor.register_scheduled(task).map_err(|error| AssemblyInvariant::from(error).into())
}
