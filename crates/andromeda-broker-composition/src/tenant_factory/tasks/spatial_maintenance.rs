//! Registration of the tasks that keep a tenant's entity spatial index exact,
//! and the wake that brings its background catch-up in.

use crate::{
    blocking_executor::TokioBlockingExecutor,
    tenant_factory::{
        TenantFactoryConfig,
        assembly_invariant::AssemblyInvariant,
        background_pacer::BackgroundPacer,
        error::TenantAssemblyError,
        spatial::location_placement,
        storage::TenantStorage,
        tasks::maintenance::classify_entity_expiry_failure,
    },
};
use andromeda_entity::{
    error::EntityError,
    port::spatial_catch_up_signal::SpatialCatchUpSignal,
    spatial_acceleration::SpatialAcceleration,
    spatial_reconciliation::{RebuildOutcome, rebuild_location_index},
    spatial_watermark::{CatchUpPass, SpatialWatermark},
};
use andromeda_retry::schedule::BackoffSchedule;
use andromeda_task_runtime::{
    criticality::TaskCriticality,
    drain_task::{DrainPassOutcome, DrainTask},
    periodic_trigger::{InitialExecution, MissedTickPolicy, PeriodicSchedule},
    registration::TaskRegistration,
    restart_policy::RestartPolicy,
    scheduled_task::ScheduledTask,
    shutdown_policy::ShutdownPolicy,
    supervisor::TaskSupervisor,
    task_name::TaskName,
    wake_trigger::{DrainFallbackPolicy, DrainWakeReceiver, WakeHandle, WakeRequest},
};
use std::{
    future::Future,
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};

/// The first sleep of an idle catch-up drain, and how long shutdown waits for
/// a catch-up pass.
///
/// A geo query takes in what changed itself and wakes the drain when it finds
/// more, and this process's writes wake it as they commit, so the fallback
/// only recovers a lost wake.
const CATCH_UP_FALLBACK_FLOOR: Duration = Duration::from_secs(1);

/// Wakes one tenant's background spatial catch-up through its drain's wake
/// handle.
struct SpatialCatchUpWaker {
    /// The catch-up drain's wake handle.
    wake: WakeHandle,
}

impl SpatialCatchUpSignal for SpatialCatchUpWaker {
    fn wake(&self) {
        match self.wake.wake() {
            WakeRequest::Scheduled | WakeRequest::Coalesced => (),
            WakeRequest::Closed => tracing::warn!(event = "spatial_catch_up_wake_closed", "the spatial catch-up drain no longer receives wakes"),
        }
    }
}

/// The catch-up signal a tenant's watermark wakes its background catch-up
/// through, wrapping the catch-up drain's wake handle.
pub(in crate::tenant_factory) fn spatial_catch_up_signal(wake: WakeHandle) -> Arc<dyn SpatialCatchUpSignal> {
    Arc::new(SpatialCatchUpWaker { wake })
}

/// Register the tasks that keep the tenant's spatial index exact under the
/// consistency mode it was composed for.
///
/// Every mode with an index rebuilds it periodically, and until the index is
/// seeded the store evaluates every geo query. Under `commit-synchronous` the
/// first pass seeds the index beside the tenant's requests, in the tenant's
/// background turn. Later passes drop the entries of entities deleted since,
/// and under `commit-synchronous` bring in the writes of another broker
/// process sharing the store. Under `watermark` a wake-driven drain takes in,
/// in the background, the changes a geo query leaves to it, and seeds the
/// index when the first geo query finds it unseeded, so a tenant loaded only
/// for its due work reads no location. A `watermark` rebuild runs only once
/// the tenant may have been written since the last one.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the configured rebuild cadence is
/// rejected or when the supervisor refuses a registration.
pub(super) fn register_spatial_workers(
    supervisor: &TaskSupervisor,
    config: &TenantFactoryConfig,
    storage: &TenantStorage,
    catch_up_wake: DrainWakeReceiver,
    pacer: Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    let cadence = config.entity.spatial_index.rebuild_interval.duration();
    match &storage.spatial {
        SpatialAcceleration::StoreVerified => Ok(()),
        SpatialAcceleration::CommitSynchronous(index) => {
            let index = Arc::clone(index);
            let source = Arc::clone(&storage.entity_ports.spatial_snapshots);
            let placement = Arc::new(location_placement(&storage.tenant)?);
            register_spatial_rebuild(supervisor, cadence, RebuildTurn::EveryTick(pacer), move || {
                let (index, source, placement) = (Arc::clone(&index), Arc::clone(&source), Arc::clone(&placement));
                async move { rebuild_location_index(&index, source.as_ref(), &placement, &TokioBlockingExecutor).await }
            })
        }
        SpatialAcceleration::Watermark(watermark) => {
            register_spatial_catch_up(supervisor, Arc::clone(watermark), cadence, catch_up_wake, Arc::clone(&pacer))?;
            let watermark = Arc::clone(watermark);
            let observed = Arc::new(pacer.written_observation());
            register_spatial_rebuild(supervisor, cadence, RebuildTurn::WhenWritten { pacer, observed }, move || {
                let watermark = Arc::clone(&watermark);
                async move { watermark.rebuild().await }
            })
        }
    }
}

/// Which ticks of the periodic rebuild read the store, and in what turn.
enum RebuildTurn {
    /// Every tick, in the tenant's background turn: an index composed
    /// `commit-synchronous` has no other way to be seeded.
    EveryTick(Arc<BackgroundPacer>),
    /// Only a tick after the tenant may have been written since the last
    /// rebuild: an index composed `watermark` is seeded by the catch-up the
    /// first geo query wakes.
    WhenWritten {
        /// The tenant's pacer.
        pacer: Arc<BackgroundPacer>,
        /// The write count the rebuild last ran under.
        observed: Arc<AtomicU64>,
    },
}

/// Register the periodic spatial rebuild at `cadence`, its ticks taken as
/// `turn` says.
///
/// The first tick comes once the tenant's tasks start, within the spread the
/// tenant's supervisor gives every scheduled task, so tenants loaded together
/// do not all read every location at once.
fn register_spatial_rebuild<Rebuild, Pass>(
    supervisor: &TaskSupervisor,
    cadence: Duration,
    turn: RebuildTurn,
    rebuild: Rebuild,
) -> Result<(), TenantAssemblyError>
where
    Rebuild: Fn() -> Pass + Send + Sync + 'static,
    Pass: Future<Output = Result<RebuildOutcome, EntityError>> + Send + 'static,
{
    let schedule = PeriodicSchedule::new(cadence, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("spatial-rebuild").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(cadence)),
        ShutdownPolicy::new(cadence),
    );
    let turn = Arc::new(turn);
    let task = ScheduledTask::new(registration, schedule, move |_execution| {
        let pass = rebuild();
        let turn = Arc::clone(&turn);
        async move {
            let pass = async move {
                let outcome = pass.await.map_err(classify_entity_expiry_failure)?;
                tracing::info!(located_entities = outcome.located_entities, "spatial rebuild completed");
                Ok(())
            };
            match turn.as_ref() {
                RebuildTurn::EveryTick(pacer) => pacer.run_serial(pass).await,
                RebuildTurn::WhenWritten { pacer, observed } => pacer.run_when_written(observed, pass).await,
            }
        }
    });
    supervisor
        .register_scheduled(task)
        .map(drop)
        .map_err(|error| AssemblyInvariant::from(error).into())
}

/// Register the wake-driven background catch-up of a `watermark` index.
///
/// A pass after a wake always runs. Without one, a pass runs on the fallback
/// timer, doubling from [`CATCH_UP_FALLBACK_FLOOR`] to the rebuild cadence,
/// when the pacer admits it. A pass that took in a backlog is followed by
/// another at once for what was written while it read.
fn register_spatial_catch_up(
    supervisor: &TaskSupervisor,
    watermark: Arc<SpatialWatermark>,
    cadence: Duration,
    wake: DrainWakeReceiver,
    pacer: Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    let fallback = DrainFallbackPolicy::new(CATCH_UP_FALLBACK_FLOOR, cadence.max(CATCH_UP_FALLBACK_FLOOR)).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("spatial-catch-up").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, fallback.schedule()),
        ShutdownPolicy::new(CATCH_UP_FALLBACK_FLOOR),
    );
    let observed = Arc::new(pacer.written_observation());
    let task = DrainTask::new(registration, fallback, move |execution| {
        let watermark = Arc::clone(&watermark);
        let pacer = Arc::clone(&pacer);
        let observed = Arc::clone(&observed);
        async move {
            pacer
                .run_drain_pass_when_written(&observed, execution.cause(), async move {
                    match watermark.catch_up().await.map_err(classify_entity_expiry_failure)? {
                        CatchUpPass::Settled => Ok(DrainPassOutcome::Idle),
                        CatchUpPass::MoreMayRemain => Ok(DrainPassOutcome::WorkMayRemain),
                    }
                })
                .await
        }
    });
    supervisor.register_drain(task, wake).map_err(|error| AssemblyInvariant::from(error).into())
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        background_pacer::BackgroundPacer,
        obligation_source::NothingOwed,
        tasks::spatial_maintenance::{RebuildTurn, register_spatial_rebuild},
    };
    use andromeda_entity::{error::EntityError, port::spatial_snapshot::ChangeHorizon, spatial_reconciliation::RebuildOutcome};
    use andromeda_task_runtime::supervisor::TaskSupervisor;
    use andromeda_tenancy::state_factory::RuntimeActivity;
    use futures::future::{BoxFuture, FutureExt};
    use std::{sync::Arc, time::Duration};
    use tokio::{runtime::Handle, sync::Notify, time::timeout};

    /// The rebuild cadence's default.
    const CADENCE: Duration = Duration::from_mins(30);

    /// A tenant's pacer, its sweeps on a 30-second cadence.
    fn pacer() -> Arc<BackgroundPacer> {
        Arc::new(BackgroundPacer::new(Duration::from_secs(30), Arc::new(NothingOwed)))
    }

    /// A rebuild that reports each pass it runs on `passes`.
    fn counted(passes: &Arc<Notify>) -> impl Fn() -> BoxFuture<'static, Result<RebuildOutcome, EntityError>> + Send + Sync + 'static {
        let passes = Arc::clone(passes);
        move || {
            let passes = Arc::clone(&passes);
            async move {
                passes.notify_one();
                Ok(RebuildOutcome {
                    located_entities: 0,
                    horizon: ChangeHorizon::new(1, Vec::new()),
                })
            }
            .boxed()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_commit_synchronous_index_is_seeded_without_waiting_a_cadence() {
        let process = TaskSupervisor::process(Handle::current());
        let supervisor = process.tenant(0);
        let passes = Arc::new(Notify::new());

        register_spatial_rebuild(&supervisor, CADENCE, RebuildTurn::EveryTick(pacer()), counted(&passes)).expect("the rebuild registers");

        // Past the ten-second spread a tenant's supervisor gives a scheduled
        // task, and far short of one cadence.
        timeout(Duration::from_secs(15), passes.notified())
            .await
            .expect("the first rebuild runs within the startup spread");
    }

    #[tokio::test(start_paused = true)]
    async fn a_watermark_rebuild_reads_nothing_until_the_tenant_may_have_been_written() {
        let process = TaskSupervisor::process(Handle::current());
        let supervisor = process.tenant(0);
        let passes = Arc::new(Notify::new());
        let pacer = pacer();
        let observed = Arc::new(pacer.written_observation());

        register_spatial_rebuild(
            &supervisor,
            Duration::from_secs(60),
            RebuildTurn::WhenWritten {
                pacer: Arc::clone(&pacer),
                observed,
            },
            counted(&passes),
        )
        .expect("the rebuild registers");
        assert!(
            timeout(Duration::from_secs(15), passes.notified()).await.is_err(),
            "the first tick of an unwritten tenant reads no location"
        );

        pacer.record_activity();
        timeout(Duration::from_secs(70), passes.notified())
            .await
            .expect("the tick after a use rebuilds");
    }
}
