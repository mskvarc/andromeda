//! The workers turning registration changes and elapsed intervals into clause
//! 5.11 context source notifications.
//!
//! One tenant runs two of them and they share a delivery half: the resident
//! processor answers a registration or subscription change, the scheduled
//! sweep answers a `timeInterval` that has elapsed. Both compact what they
//! notify through the JSON-LD engine, so they are composed together.
//!
//! The sweep is background work and runs on the background stores. The
//! processor answers changes, which requests commit, so it runs on the serving
//! stores beside them, and loads its Subscriptions the first time a change
//! needs them: a tenant loaded for background work whose registrations and
//! context source Subscriptions do not change opens no serving connection for
//! it.

use crate::{
    event::queued_handoff::settle,
    tenant_factory::{
        assembly_invariant::AssemblyInvariant,
        error::TenantAssemblyError,
        periodic_due::PeriodicSweep,
        storage::TenantStorage,
        tasks::{
            PeriodicSweepDrive,
            notification_schedule::{register_notification_schedule, register_periodic_wake},
            notification_worker_failure::{ChangeChannel, NotificationWorkerFailure, channel_closed, worker_notification_failure},
            periodic_evaluation::periodic_pass,
        },
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_delivery::dispatch::TransportDispatcher;
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_model::notification::CsrChangeEvent;
use andromeda_notification::{
    csource_change_order::CsourceChangeOrder,
    csource_interval::CsourceIntervalNotificationOperation,
    csource_processor::{CsourceNotificationProcessor, CsourceNotificationProcessorDeps},
    notified_registration_store::NotifiedRegistrationStore,
};
use andromeda_postgresql_context_store::csource_subscription::{
    notified_registrations::NotifiedRegistrationLedger,
    repo::CsourceSubscriptionRepository,
    revision_ledger::CsourceRevisionLedger,
};
use andromeda_registration::store::RegistrationStore;
use andromeda_retry::schedule::BackoffSchedule;
use andromeda_subscription::{
    change::CsourceSubscriptionChange,
    store::{interval_schedule::IntervalSchedule, notification_accounting::NotificationAccounting, subscription_lookup::SubscriptionLookup},
};
use andromeda_task_runtime::{
    criticality::TaskCriticality,
    detached_work::DetachedWork,
    failure::TaskFailure,
    registration::TaskRegistration,
    resident_task::ResidentTask,
    restart_policy::RestartPolicy,
    shutdown_policy::ShutdownPolicy,
    supervisor::TaskSupervisor,
    task_name::TaskName,
    wake_trigger::{DrainWakeReceiver, WakeHandle, wake_channel},
};
use andromeda_tenancy::tenant_ref::TenantRef;
use std::{sync::Arc, time::Duration};
use tokio::sync::{
    Mutex,
    OnceCell,
    broadcast,
    broadcast::error::{RecvError, TryRecvError},
    mpsc,
};

/// The change streams a context-source notification worker reacts to.
///
/// The two travel together because one resident worker selects over both:
/// clause 5.11 notifications are produced from registration changes, evaluated
/// against the context-source subscriptions the second stream keeps current.
pub(super) struct CsourceNotificationStreams {
    /// The one reader of the queue of registration lifecycle changes evaluated
    /// against context-source subscriptions, held across worker restarts.
    pub(super) registrations: Arc<Mutex<mpsc::Receiver<CsrChangeEvent>>>,
    /// The hand-offs of writes that found the registration queue full, which
    /// the worker waits for when it stops.
    pub(super) handoffs: DetachedWork,
    /// Context-source subscription changes keeping the evaluated set current.
    pub(super) subscriptions: broadcast::Sender<CsourceSubscriptionChange>,
    /// The longest a stop spends evaluating what the tenant holds; it is the
    /// worker's shutdown grace.
    pub(super) drain_timeout: Duration,
}

/// Everything a context source notification worker addresses, gathered so a
/// resident restart can rebuild its processor from owned handles.
///
/// The resident task's closure is re-entered on every restart and cannot
/// borrow the tenant's storage, so each port is cloned once here rather than
/// reached for through a handle to everything.
struct CsourceNotificationPorts {
    /// The tenant branch the subscriptions and registrations are read from.
    target: ContextTarget,
    /// The context source subscriptions evaluated against every change.
    lookup: Arc<dyn SubscriptionLookup>,
    /// Where each notification claims its subscription's slot and records its
    /// outcome.
    accounting: Arc<dyn NotificationAccounting>,
    /// The registrations a notification reports.
    registrations: Arc<dyn RegistrationStore>,
    /// The registrations each subscription was notified of.
    notified: Arc<dyn NotifiedRegistrationStore>,
    /// The order the registrations and subscriptions were written in.
    order: Arc<dyn CsourceChangeOrder>,
    /// The processor compacting a notified registration.
    engine: JsonLdEngine,
    /// The dispatcher every transport binding is reached through.
    transport: Arc<TransportDispatcher>,
    /// The tenant a notification is addressed under.
    tenant: TenantRef,
}

/// Register both context source notification workers for one tenant: the
/// processor over the serving stores of `storage`, the sweep over its
/// background stores and `csource_subscriptions`, the background store of its
/// context source Subscriptions.
///
/// # Errors
///
/// Returns [`TenantAssemblyError`] when the supervisor refuses a registration.
pub(super) fn register_csource_notification_workers(
    supervisor: &TaskSupervisor,
    storage: &TenantStorage,
    transport: &Arc<TransportDispatcher>,
    csource_subscriptions: Arc<CsourceSubscriptionRepository>,
    streams: CsourceNotificationStreams,
    drive: PeriodicSweepDrive,
) -> Result<(), TenantAssemblyError> {
    // Both streams change what a periodic csource notification would report: the
    // registrations it carries (clause 5.11.7) and the subscription set it is
    // evaluated against. The processor, the one reader of the registration
    // queue, wakes the sweep on each registration change; the wake coalesces.
    let (interval_wake, interval_receiver) = wake_channel();
    let subscription_changes = streams.subscriptions.clone();
    let serving_subscriptions = Arc::new(storage.serving.csource_subscription_repository());
    register_csource_notification_processor(
        supervisor,
        streams,
        interval_wake.clone(),
        CsourceNotificationPorts {
            target: storage.live_target.clone(),
            lookup: Arc::clone(&serving_subscriptions) as Arc<dyn SubscriptionLookup>,
            accounting: serving_subscriptions,
            registrations: Arc::clone(&storage.serving.registrations) as Arc<dyn RegistrationStore>,
            notified: Arc::new(NotifiedRegistrationLedger::new(&storage.serving.pool)),
            order: Arc::new(CsourceRevisionLedger::new(&storage.serving.pool)),
            engine: storage.serving.engine.clone(),
            transport: Arc::clone(transport),
            tenant: storage.tenant.clone(),
        },
    )?;
    register_csource_interval_notification(
        supervisor,
        Arc::new(CsourceIntervalNotificationOperation::new(
            storage.live_target.clone(),
            Arc::clone(&csource_subscriptions) as Arc<dyn IntervalSchedule>,
            csource_subscriptions,
            Arc::clone(&storage.background.registrations) as Arc<dyn RegistrationStore>,
            storage.background.engine.clone(),
            Arc::clone(transport),
            storage.tenant.clone(),
        )),
        IntervalWake {
            handle: interval_wake,
            receiver: interval_receiver,
            subscription_changes,
        },
        drive,
    )
}

/// What wakes the periodic context source sweep before its schedule.
struct IntervalWake {
    /// The handle the subscription stream pulses the sweep through.
    handle: WakeHandle,
    /// The receiver the sweep's drain waits on.
    receiver: DrainWakeReceiver,
    /// Context-source subscription changes, each of which wakes the sweep.
    subscription_changes: broadcast::Sender<CsourceSubscriptionChange>,
}

/// Register the resident worker that evaluates committed registration changes
/// against the cached context source Subscriptions (clause 5.11).
///
/// Each attempt loads the cache the first time a change needs it. Subscription
/// changes keep it current, and pending ones are applied before each
/// registration change is evaluated; a lagged stream reloads a loaded cache.
/// Each registration change also wakes the periodic sweep. On cancellation the
/// queued registration changes are evaluated before the worker stops; a
/// closed channel fails the attempt, retried after one second.
fn register_csource_notification_processor(
    supervisor: &TaskSupervisor,
    streams: CsourceNotificationStreams,
    interval_wake: WakeHandle,
    ports: CsourceNotificationPorts,
) -> Result<(), TenantAssemblyError> {
    let CsourceNotificationStreams {
        registrations: registration_changes,
        handoffs,
        subscriptions: subscription_changes,
        drain_timeout,
    } = streams;
    let CsourceNotificationPorts {
        target,
        lookup,
        accounting,
        registrations: registration_store,
        notified,
        order,
        engine,
        transport,
        tenant,
    } = ports;
    let restart_delay = Duration::from_secs(1);
    let name = TaskName::try_from("csource-notification-events").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::TenantDegrading,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(restart_delay)),
        ShutdownPolicy::new(drain_timeout),
    );
    let task = ResidentTask::new(registration, move |execution| {
        let registration_changes = Arc::clone(&registration_changes);
        let interval_wake = interval_wake.clone();
        let handoffs = handoffs.clone();
        let mut subscription_receiver = subscription_changes.subscribe();
        let processor = CsourceNotificationProcessor::new(CsourceNotificationProcessorDeps {
            target: target.clone(), // clone: the closure runs once per attempt, so each attempt takes its own target.
            lookup: Arc::clone(&lookup),
            accounting: Arc::clone(&accounting),
            csr_repo: Arc::clone(&registration_store),
            notified: Arc::clone(&notified),
            order: Arc::clone(&order),
            engine: engine.clone(),
            transport: Arc::clone(&transport),
            tenant: tenant.clone(), // clone: the closure runs once per attempt, so each attempt takes its own tenant.
        });
        async move {
            let mut registration_receiver = registration_changes.lock_owned().await;
            let cache = OnceCell::new();
            execution.mark_running();
            loop {
                tokio::select! {
                    () = execution.cancellation().cancelled() => {
                        return settle(&handoffs, &mut registration_receiver, |event| async {
                            loaded(&processor, &cache).await?;
                            processor.apply_registration_change(event).await;
                            Ok(())
                        })
                        .await;
                    }
                    received = subscription_receiver.recv() => match received {
                        Ok(change) => {
                            loaded(&processor, &cache).await?;
                            processor.apply_subscription_change(change).await;
                        }
                        Err(RecvError::Lagged(skipped)) => {
                            tracing::debug!(skipped, "context-source subscription stream lagged; reloading policy cache");
                            reload_loaded(&processor, &cache).await?;
                        }
                        Err(RecvError::Closed) => return Err(channel_closed(ChangeChannel::CsourceSubscription)),
                    },
                    received = registration_receiver.recv() => match received {
                        Some(event) => {
                            loaded(&processor, &cache).await?;
                            loop {
                                match subscription_receiver.try_recv() {
                                    Ok(change) => processor.apply_subscription_change(change).await,
                                    Err(TryRecvError::Lagged(skipped)) => {
                                        tracing::debug!(skipped, "context-source subscription stream lagged before registration evaluation; reloading policy cache");
                                        processor.reload_cache().await.map_err(worker_notification_failure)?;
                                    }
                                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                                }
                            }
                            // The sweep reads the store, so it is woken whether or
                            // not this evaluation sends anything.
                            let _ = interval_wake.wake();
                            processor.apply_registration_change(event).await;
                        }
                        None => return Err(channel_closed(ChangeChannel::Registration)),
                    },
                }
            }
        }
    });
    supervisor
        .register_resident(task)
        .map(drop)
        .map_err(|error| AssemblyInvariant::from(error).into())
}

/// Load `processor`'s cache unless `cache` records that this attempt has.
///
/// # Errors
///
/// Returns the worker failure the store's refusal to list the Subscriptions
/// classifies as; the cache stays unloaded and the next change tries again.
async fn loaded(processor: &CsourceNotificationProcessor, cache: &OnceCell<()>) -> Result<(), TaskFailure<NotificationWorkerFailure>> {
    load_once(cache, || processor.reload_cache()).await.map_err(worker_notification_failure)
}

/// Reload `processor`'s cache if this attempt loaded it.
///
/// # Errors
///
/// Returns the worker failure the store's refusal to list the Subscriptions
/// classifies as.
async fn reload_loaded(processor: &CsourceNotificationProcessor, cache: &OnceCell<()>) -> Result<(), TaskFailure<NotificationWorkerFailure>> {
    reload_if_loaded(cache, || processor.reload_cache()).await.map_err(worker_notification_failure)
}

/// Run `load` unless `cache` records that it once ran to completion.
///
/// # Errors
///
/// Returns the error `load` fails with; `cache` then records nothing, so the
/// next call runs `load` again.
async fn load_once<E, Fut>(cache: &OnceCell<()>, load: impl FnOnce() -> Fut) -> Result<(), E>
where
    Fut: Future<Output = Result<(), E>>,
{
    cache.get_or_try_init(load).await.map(drop)
}

/// Run `load` again if `cache` records that it once ran to completion: what
/// was never loaded is read current when a change first needs it.
///
/// # Errors
///
/// Returns the error `load` fails with.
async fn reload_if_loaded<E, Fut>(cache: &OnceCell<()>, load: impl FnOnce() -> Fut) -> Result<(), E>
where
    Fut: Future<Output = Result<(), E>>,
{
    match cache.get() {
        Some(()) => load().await,
        None => Ok(()),
    }
}

/// Register the periodic context source sweep, woken early by every context
/// source Subscription change and by an evaluation a full pass refused.
fn register_csource_interval_notification(
    supervisor: &TaskSupervisor,
    operation: Arc<CsourceIntervalNotificationOperation>,
    wake: IntervalWake,
    drive: PeriodicSweepDrive,
) -> Result<(), TenantAssemblyError> {
    let IntervalWake {
        handle,
        receiver,
        subscription_changes,
    } = wake;
    let rerun = handle.clone();
    register_periodic_wake(
        supervisor,
        "csource-notification-interval-subscription-wake",
        handle,
        ChangeChannel::CsourceSubscription,
        subscription_changes,
    )?;
    let PeriodicSweepDrive { pacing, evaluations } = drive;
    let pacer = Arc::clone(&pacing.pacer);
    register_notification_schedule(
        supervisor,
        "csource-notification-interval",
        PeriodicSweep::ContextSource,
        receiver,
        pacing,
        move |cutoff| {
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
        },
    )
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::tasks::csource_notification::{load_once, reload_if_loaded};
    use pretty_assertions::assert_eq;
    use std::{
        future,
        sync::atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::OnceCell;

    /// A load that counts its runs and answers `outcome`.
    fn counted(runs: &AtomicUsize, outcome: Result<(), &'static str>) -> impl FnOnce() -> future::Ready<Result<(), &'static str>> {
        move || {
            runs.fetch_add(1, Ordering::SeqCst);
            future::ready(outcome)
        }
    }

    #[tokio::test]
    async fn the_cache_is_read_only_when_a_change_first_needs_it_and_then_once() {
        let (cache, runs) = (OnceCell::new(), AtomicUsize::new(0));

        reload_if_loaded(&cache, counted(&runs, Ok(()))).await.expect("nothing to reload");
        assert_eq!(runs.load(Ordering::SeqCst), 0, "a lag before any change reads nothing");
        load_once(&cache, counted(&runs, Ok(()))).await.expect("the load succeeds");
        load_once(&cache, counted(&runs, Ok(()))).await.expect("the cache is loaded");
        assert_eq!(runs.load(Ordering::SeqCst), 1, "later changes find the cache loaded");
        reload_if_loaded(&cache, counted(&runs, Ok(()))).await.expect("the reload succeeds");
        assert_eq!(runs.load(Ordering::SeqCst), 2, "a lag after the load reads the cache again");
    }

    #[tokio::test]
    async fn a_load_that_failed_leaves_the_cache_unloaded_for_the_next_change() {
        let (cache, runs) = (OnceCell::new(), AtomicUsize::new(0));

        assert_eq!(load_once(&cache, counted(&runs, Err("refused"))).await, Err("refused"));
        reload_if_loaded(&cache, counted(&runs, Ok(()))).await.expect("nothing to reload");
        assert_eq!(runs.load(Ordering::SeqCst), 1, "a cache that never loaded is not reloaded");
        load_once(&cache, counted(&runs, Ok(()))).await.expect("the load succeeds");
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the next change loads it");
    }
}
