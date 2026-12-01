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
    spatial_reconciliation::rebuild_location_index,
    spatial_watermark::{CatchUpPass, Refresh, SpatialWatermark},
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
/// first pass seeds the index beside the tenant's requests. Later passes drop
/// the entries of entities deleted since, and under `commit-synchronous` bring
/// in the writes of another broker process sharing the store. Under
/// `watermark` a wake-driven drain takes in, in the background, the changes a
/// geo query leaves to it, and seeds the index once the first geo query has
/// asked for it; the index is read only then and never before, so a tenant
/// that serves no geo query reads no location. A `watermark` rebuild runs only
/// on a seeded index, only once the tenant may have been written since the
/// last tick that ran, and not in the first pass after the seed. Every rebuild
/// and catch-up reads through the background stores.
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
            let source = Arc::clone(&storage.background.entity_ports.spatial_snapshots);
            let placement = Arc::new(location_placement(&storage.tenant)?);
            register_spatial_rebuild(supervisor, cadence, RebuildTicks::EveryTick, move || {
                let (index, source, placement) = (Arc::clone(&index), Arc::clone(&source), Arc::clone(&placement));
                async move {
                    rebuild_location_index(&index, source.as_ref(), &placement, &TokioBlockingExecutor)
                        .await
                        .map(Refresh::Rebuilt)
                }
            })
        }
        SpatialAcceleration::Watermark(watermark) => {
            register_spatial_catch_up(supervisor, Arc::clone(watermark), cadence, catch_up_wake, Arc::clone(&pacer))?;
            register_watermark_rebuild(supervisor, Arc::clone(watermark), cadence, pacer)
        }
    }
}

/// Register the periodic rebuild of a `watermark` index, which reads only
/// through [`SpatialWatermark::refresh`] and only on a tick after the tenant
/// may have been written.
fn register_watermark_rebuild(
    supervisor: &TaskSupervisor,
    watermark: Arc<SpatialWatermark>,
    cadence: Duration,
    pacer: Arc<BackgroundPacer>,
) -> Result<(), TenantAssemblyError> {
    let observed = Arc::new(pacer.written_observation());
    register_spatial_rebuild(supervisor, cadence, RebuildTicks::WhenWritten { pacer, observed }, move || {
        let watermark = Arc::clone(&watermark);
        async move { watermark.refresh().await }
    })
}

/// Which ticks of the periodic rebuild read the store.
enum RebuildTicks {
    /// Every tick: an index composed `commit-synchronous` has no other way to
    /// be seeded.
    EveryTick,
    /// Only a tick after the tenant may have been written since the last tick
    /// that ran: an index composed `watermark` is seeded by the catch-up the
    /// first geo query wakes, and its pass reads nothing until then, nor in the
    /// first pass after the seed.
    WhenWritten {
        /// The tenant's pacer.
        pacer: Arc<BackgroundPacer>,
        /// The write count the rebuild last ran under.
        observed: Arc<AtomicU64>,
    },
}

/// Register the periodic spatial rebuild at `cadence`, reading the store on
/// the ticks `ticks` names.
///
/// The first tick comes once the tenant's tasks start, within the spread the
/// tenant's supervisor gives every scheduled task, so tenants loaded together
/// do not all read every location at once. A pass reporting
/// [`Refresh::Unseeded`] or [`Refresh::JustSeeded`] read nothing and is logged
/// only at debug level.
fn register_spatial_rebuild<Rebuild, Pass>(
    supervisor: &TaskSupervisor,
    cadence: Duration,
    ticks: RebuildTicks,
    rebuild: Rebuild,
) -> Result<(), TenantAssemblyError>
where
    Rebuild: Fn() -> Pass + Send + Sync + 'static,
    Pass: Future<Output = Result<Refresh, EntityError>> + Send + 'static,
{
    let schedule = PeriodicSchedule::new(cadence, InitialExecution::Immediate, MissedTickPolicy::Skip).map_err(AssemblyInvariant::from)?;
    let name = TaskName::try_from("spatial-rebuild").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::Observed,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(cadence)),
        ShutdownPolicy::new(cadence),
    );
    let ticks = Arc::new(ticks);
    let task = ScheduledTask::new(registration, schedule, move |_execution| {
        let pass = rebuild();
        let ticks = Arc::clone(&ticks);
        async move {
            let pass = async move {
                match pass.await.map_err(classify_entity_expiry_failure)? {
                    Refresh::Rebuilt(outcome) => tracing::info!(located_entities = outcome.located_entities, "spatial rebuild completed"),
                    Refresh::Unseeded => tracing::debug!("spatial rebuild skipped: the index is not seeded"),
                    Refresh::JustSeeded => tracing::debug!("spatial rebuild skipped: the index was just seeded"),
                }
                Ok(())
            };
            match ticks.as_ref() {
                RebuildTicks::EveryTick => pass.await,
                RebuildTicks::WhenWritten { pacer, observed } => pacer.run_when_written(observed, pass).await,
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
        spatial::compose_spatial,
        tasks::spatial_maintenance::{RebuildTicks, register_spatial_rebuild, register_watermark_rebuild, spatial_catch_up_signal},
    };
    use andromeda_configuration::schema::entity::spatial_index::SpatialConsistency;
    use andromeda_entity::{
        error::EntityError,
        port::spatial_snapshot::{BoundedChangeRead, ChangeHorizon, EntitySpatialSnapshotSource, LocationRead, LocationSink},
        spatial_acceleration::SpatialAcceleration,
        spatial_reconciliation::RebuildOutcome,
        spatial_watermark::Refresh,
    };
    use andromeda_task_runtime::{supervisor::TaskSupervisor, wake_trigger::wake_channel};
    use andromeda_tenancy::{state_factory::RuntimeActivity, tenant_ref::TenantRef};
    use futures::future::{BoxFuture, FutureExt};
    use std::{
        num::NonZeroUsize,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{
        runtime::Handle,
        sync::Notify,
        time::{sleep, timeout},
    };

    /// The rebuild cadence's default.
    const CADENCE: Duration = Duration::from_mins(30);

    /// A tenant's pacer, its sweeps on a 30-second cadence.
    fn pacer() -> Arc<BackgroundPacer> {
        Arc::new(BackgroundPacer::new(Duration::from_secs(30), Arc::new(NothingOwed)))
    }

    /// A rebuild that reports each pass it runs on `passes`, every pass
    /// ending as `refresh`.
    fn counted_as(passes: &Arc<Notify>, refresh: Refresh) -> impl Fn() -> BoxFuture<'static, Result<Refresh, EntityError>> + Send + Sync + 'static {
        let passes = Arc::clone(passes);
        move || {
            let passes = Arc::clone(&passes);
            let refresh = refresh.clone();
            async move {
                passes.notify_one();
                Ok(refresh)
            }
            .boxed()
        }
    }

    /// A rebuild that reports each pass it runs on `passes`.
    fn counted(passes: &Arc<Notify>) -> impl Fn() -> BoxFuture<'static, Result<Refresh, EntityError>> + Send + Sync + 'static {
        counted_as(
            passes,
            Refresh::Rebuilt(RebuildOutcome {
                located_entities: 0,
                horizon: ChangeHorizon::new(1, Vec::new()),
            }),
        )
    }

    #[tokio::test(start_paused = true)]
    async fn a_commit_synchronous_index_is_seeded_without_waiting_a_cadence() {
        let process = TaskSupervisor::process(Handle::current());
        let supervisor = process.tenant(0);
        let passes = Arc::new(Notify::new());

        register_spatial_rebuild(&supervisor, CADENCE, RebuildTicks::EveryTick, counted(&passes)).expect("the rebuild registers");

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
            RebuildTicks::WhenWritten {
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

    #[tokio::test(start_paused = true)]
    async fn a_watermark_rebuild_task_keeps_running_after_a_pass_reporting_an_unseeded_index() {
        let process = TaskSupervisor::process(Handle::current());
        let supervisor = process.tenant(0);
        let passes = Arc::new(Notify::new());
        let pacer = pacer();
        let observed = Arc::new(pacer.written_observation());
        pacer.record_activity();

        register_spatial_rebuild(
            &supervisor,
            Duration::from_secs(60),
            RebuildTicks::WhenWritten {
                pacer: Arc::clone(&pacer),
                observed,
            },
            counted_as(&passes, Refresh::Unseeded),
        )
        .expect("the rebuild registers");
        timeout(Duration::from_secs(15), passes.notified())
            .await
            .expect("the first tick of a used tenant runs the pass");

        pacer.record_activity();
        timeout(Duration::from_secs(70), passes.notified())
            .await
            .expect("the task keeps running after an unseeded pass");
    }

    /// A store holding no location, which counts every read it answers.
    #[derive(Default)]
    struct CountingSource {
        /// The reads answered so far, of any kind.
        reads: AtomicUsize,
    }

    impl CountingSource {
        fn answer(&self) -> LocationRead {
            self.reads.fetch_add(1, Ordering::SeqCst);
            LocationRead {
                locations: Vec::new(),
                horizon: ChangeHorizon::new(1, Vec::new()),
            }
        }
    }

    impl EntitySpatialSnapshotSource for CountingSource {
        fn locations<'life0, 'async_trait>(&'life0 self, _sink: Arc<dyn LocationSink>) -> BoxFuture<'async_trait, Result<ChangeHorizon, EntityError>>
        where
            'life0: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(self.answer().horizon) })
        }

        fn locations_changed_since<'life0, 'life1, 'async_trait>(
            &'life0 self,
            _horizon: &'life1 ChangeHorizon,
        ) -> BoxFuture<'async_trait, Result<LocationRead, EntityError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(self.answer()) })
        }

        fn locations_changed_within<'life0, 'life1, 'async_trait>(
            &'life0 self,
            _horizon: &'life1 ChangeHorizon,
            _bound: NonZeroUsize,
        ) -> BoxFuture<'async_trait, Result<BoundedChangeRead, EntityError>>
        where
            'life0: 'async_trait,
            'life1: 'async_trait,
            Self: 'async_trait,
        {
            Box::pin(async { Ok(BoundedChangeRead::Within(self.answer())) })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_watermark_rebuild_task_reads_nothing_for_an_unasked_tenant_and_nothing_in_the_pass_after_the_seed() {
        let process = TaskSupervisor::process(Handle::current());
        let supervisor = process.tenant(0);
        let counting = Arc::new(CountingSource::default());
        let source: Arc<dyn EntitySpatialSnapshotSource> = Arc::clone(&counting) as Arc<dyn EntitySpatialSnapshotSource>;
        let (wake, _receiver) = wake_channel();
        let spatial = compose_spatial(
            SpatialConsistency::Watermark,
            &source,
            &source,
            &TenantRef::UnnamedDefault,
            spatial_catch_up_signal(wake),
        )
        .expect("the configuration composes");
        let SpatialAcceleration::Watermark(watermark) = spatial else {
            panic!("the watermark mode composes a watermark");
        };
        let pacer = pacer();
        register_watermark_rebuild(&supervisor, Arc::clone(&watermark), Duration::from_secs(60), Arc::clone(&pacer)).expect("the rebuild registers");

        pacer.record_activity();
        sleep(Duration::from_secs(70)).await;
        assert_eq!(
            counting.reads.load(Ordering::SeqCst),
            0,
            "a used tenant no geo query asked about reads no location"
        );

        assert!(
            watermark.narrow(|_index| ()).await.expect("the store is readable").is_none(),
            "an unseeded index narrows nothing"
        );
        watermark.catch_up().await.expect("the store is readable");
        assert_eq!(counting.reads.load(Ordering::SeqCst), 1, "the seed reads once");

        pacer.record_activity();
        sleep(Duration::from_secs(70)).await;
        assert_eq!(counting.reads.load(Ordering::SeqCst), 1, "the first pass after the seed reads nothing");

        pacer.record_activity();
        sleep(Duration::from_secs(70)).await;
        assert_eq!(counting.reads.load(Ordering::SeqCst), 2, "the next pass rebuilds");
    }
}
