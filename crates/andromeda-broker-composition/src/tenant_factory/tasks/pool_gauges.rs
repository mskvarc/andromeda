//! Periodic sampling of one tenant's connections, those of its serving pool,
//! its planned sessions and its background pool, into the metrics gauges.

use crate::tenant_factory::{assembly_invariant::AssemblyInvariant, error::TenantAssemblyError};
use andromeda_postgresql_pool::planned_sessions::PlannedSessions;
use andromeda_retry::schedule::BackoffSchedule;
use andromeda_task_runtime::{
    criticality::TaskCriticality,
    failure::TaskFailure,
    periodic_trigger::{InitialExecution, MissedTickPolicy, PeriodicSchedule},
    registration::TaskRegistration,
    restart_policy::RestartPolicy,
    scheduled_task::ScheduledTask,
    shutdown_policy::ShutdownPolicy,
    supervisor::TaskSupervisor,
    task_name::TaskName,
};
use andromeda_telemetry::{
    pool::{PoolGauges, PoolSample},
    tenant_label::TenantLabel,
};
use andromeda_tenancy::tenant_ref::TenantRef;
use sqlx::PgPool;
use std::{convert::Infallible, time::Duration};

/// How often the pool occupancy is sampled.
const SAMPLE_CADENCE: Duration = Duration::from_secs(5);

/// Register the task that publishes the occupancy of the tenant's
/// connections, its `serving` pool, its `planned_sessions` and its
/// `background` pool together, every few seconds.
///
/// The gauges are cheap reads of pool counters, so the task is merely observed:
/// its failure never degrades the tenant.
pub(super) fn register_pool_gauges(
    supervisor: &TaskSupervisor,
    serving: PgPool,
    planned_sessions: Option<PlannedSessions>,
    background: PgPool,
    tenant: &TenantRef,
) -> Result<(), TenantAssemblyError> {
    let schedule = PeriodicSchedule::new(SAMPLE_CADENCE, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("pool-gauges").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(SAMPLE_CADENCE)),
        ShutdownPolicy::new(SAMPLE_CADENCE),
    );
    let gauges = PoolGauges::for_tenant(TenantLabel::from(tenant));
    let task = ScheduledTask::new(registration, schedule, move |_execution| {
        let sample = PoolSample {
            open: serving
                .size()
                .saturating_add(planned_sessions.as_ref().map_or(0, |sessions| sessions.pool().size()))
                .saturating_add(background.size()),
            idle: serving
                .num_idle()
                .saturating_add(planned_sessions.as_ref().map_or(0, |sessions| sessions.pool().num_idle()))
                .saturating_add(background.num_idle()),
        };
        let gauges = gauges.clone(); // clone: the closure runs once per pass, so each pass takes its own copy of the gauge labels.
        async move {
            gauges.record(sample);
            Ok::<(), TaskFailure<Infallible>>(())
        }
    });
    supervisor
        .register_scheduled(task)
        .map(drop)
        .map_err(|error| AssemblyInvariant::from(error).into())
}
