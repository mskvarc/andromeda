//! The resident worker following one tenant's committed entity changes and
//! Subscription changes for clause 5.8 notifications.
//!
//! Under live delivery the worker hands each committed change to the lane of
//! its entity, where the live processor evaluates it over the serving stores
//! the requests that committed it hold connections of. Under either mode it
//! keeps the subscription cache current: the changes reach the cache as they
//! commit, and the worker releases what they superseded, reloading the cache
//! when it may have missed a change.
//!
//! The build loads the cache, so the worker's first attempt finds it loaded
//! and reads nothing. A later attempt, and a stream that lagged, read it again
//! through the serving stores: the worker reads the queue committed changes
//! wait on for room, so it never waits behind a long background transaction
//! for the tenant's one background connection.

use crate::{
    event::queued_handoff::settle,
    tenant_factory::{
        assembly_invariant::AssemblyInvariant,
        error::TenantAssemblyError,
        storage::BuiltCache,
        tasks::{
            abandoned_drain::EntityDrain,
            notification_worker_failure::{ChangeChannel, channel_closed, evaluation_lane_stopped, worker_notification_failure},
        },
    },
};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_federation::operation_answers::holding_answers;
use andromeda_jsonld::operation_hit_scope::run_in_operation_scope;
use andromeda_notification::{
    error::NotificationError,
    pending_change::{PendingChange, PendingCommits},
    processor::NotificationProcessor,
};
use andromeda_retry::schedule::BackoffSchedule;
use andromeda_subscription::{cache::SubscriptionCache, change::SubscriptionChange, store::subscription_lookup::SubscriptionLookup};
use andromeda_task_runtime::{
    criticality::TaskCriticality,
    detached_work::DetachedWork,
    keyed_lanes::KeyedLanes,
    registration::TaskRegistration,
    resident_task::ResidentTask,
    restart_policy::RestartPolicy,
    shutdown_policy::ShutdownPolicy,
    supervisor::TaskSupervisor,
    task_name::TaskName,
};
use std::{
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{
    Mutex,
    broadcast,
    broadcast::error::{RecvError, TryRecvError},
    mpsc,
};

/// Committed entity changes one live evaluation lane queues behind the change
/// it is evaluating; a full lane holds the rest in the tenant's change queue.
const LIVE_LANE_DEPTH: NonZeroUsize = NonZeroUsize::MIN.saturating_add(31);

/// How the tenant's committed entity changes reach their notifications.
#[derive(Clone)]
pub(super) enum ChangeEvaluation {
    /// Changes are queued in memory and evaluated by the resident worker's
    /// lanes after commit, through this processor over the serving stores.
    Live(Arc<NotificationProcessor>),
    /// Notifications are written in the commit and sent by the durable drain;
    /// no evaluation lanes run.
    Durable,
}

/// The change streams the resident notification processor reacts to.
pub(super) struct EntityNotificationStreams {
    /// The one reader of the queue of committed entity changes, held across
    /// restarts so a change queued meanwhile is still evaluated.
    pub(super) entity_changes: Arc<Mutex<mpsc::Receiver<PendingChange>>>,
    /// The hand-offs of writes that found the entity queue full, which the
    /// processor waits for when it stops.
    pub(super) handoffs: DetachedWork,
    /// The changes handed to evaluation and not yet evaluated.
    pub(super) commits: Arc<PendingCommits>,
    /// Subscription changes keeping the evaluated set current.
    pub(super) subscription_changes: broadcast::Sender<SubscriptionChange>,
}

/// How the worker reads the tenant's subscription cache again.
pub(super) struct CacheReload {
    /// The tenant's one subscription cache.
    pub(super) cache: Arc<SubscriptionCache>,
    /// The live branch whose Subscriptions it holds.
    pub(super) target: ContextTarget,
    /// The tenant's entity Subscriptions over the serving stores.
    pub(super) lookup: Arc<dyn SubscriptionLookup>,
    /// How the build left the cache, which the first attempt keeps when the
    /// build loaded it.
    pub(super) built: BuiltCache,
}

impl CacheReload {
    /// Read the live Subscriptions into the cache again.
    ///
    /// # Errors
    ///
    /// Returns [`NotificationError::Subscription`] when the store cannot list
    /// them; the cache is then left as it was.
    async fn reload(&self) -> Result<(), NotificationError> {
        self.cache.reload(&self.target, self.lookup.as_ref()).await.map_err(Into::into)
    }
}

/// How wide live evaluation runs and how long one notification may take.
#[derive(Clone, Copy)]
pub(super) struct EvaluationLimits {
    /// The evaluation lanes running concurrently.
    pub(super) lanes: NonZeroUsize,
    /// The longest a stop spends evaluating what the tenant holds; it is the
    /// processor's shutdown grace, and the configuration holds it to at least
    /// one notification's delivery deadline.
    pub(super) drain_timeout: Duration,
}

/// Start the lanes live delivery evaluates committed entity changes on, none
/// under durable delivery.
///
/// Clause 5.8.6 notifies each change of a watched attribute, and the changes of
/// one Entity reach a subscriber in the order they were committed (clause
/// 5.5.11.2 orders the updates of one Entity in a batch chronologically), so a
/// change waits only for the earlier changes of its own Entity.
fn live_evaluation_lanes(evaluation: &ChangeEvaluation, width: NonZeroUsize) -> Option<KeyedLanes<PendingChange>> {
    match evaluation {
        ChangeEvaluation::Durable => None,
        ChangeEvaluation::Live(processor) => {
            let processor = Arc::clone(processor);
            Some(KeyedLanes::start(width, LIVE_LANE_DEPTH, move |change: PendingChange| {
                let processor = Arc::clone(&processor);
                async move {
                    // Clause 5.13.3.5: counting one hit per context per
                    // operation means the notification's own context
                    // resolutions count once for this change, distinct
                    // from the write that produced it.
                    run_in_operation_scope(holding_answers(processor.apply_entity_change(change))).await;
                }
            }))
        }
    }
}

/// Register the resident entity notification worker. Under live delivery it
/// dispatches each queued change to its entity's lane and settles the queue on
/// cancellation; under durable delivery it follows only Subscription changes.
/// `processor` releases what each Subscription change superseded; every
/// attempt but a first one finding the build's cache, and every lagged
/// stream, reads the cache again through `reload`; a closed channel fails the
/// attempt.
pub(super) fn register_notification_processor(
    supervisor: &TaskSupervisor,
    streams: EntityNotificationStreams,
    processor: Arc<NotificationProcessor>,
    reload: CacheReload,
    evaluation: ChangeEvaluation,
    limits: EvaluationLimits,
) -> Result<(), TenantAssemblyError> {
    let EntityNotificationStreams {
        entity_changes,
        handoffs,
        commits,
        subscription_changes,
    } = streams;
    let EvaluationLimits { lanes: width, drain_timeout } = limits;
    let restart_delay = Duration::from_secs(1);
    let name = TaskName::try_from("notification-events").map_err(AssemblyInvariant::from)?;
    let registration = TaskRegistration::new(
        name,
        TaskCriticality::TenantDegrading,
        RestartPolicy::transient(u32::MAX, BackoffSchedule::constant(restart_delay)),
        ShutdownPolicy::new(drain_timeout),
    );
    let reload = Arc::new(reload);
    let first_attempt = Arc::new(AtomicBool::new(true));
    let task = ResidentTask::new(registration, move |execution| {
        let reload = Arc::clone(&reload);
        let keeps_built = first_attempt.swap(false, Ordering::AcqRel) && reload.built == BuiltCache::Loaded;
        let commits = Arc::clone(&commits);
        let handoffs = handoffs.clone();
        let entity_changes = Arc::clone(&entity_changes);
        let mut subscription_receiver = subscription_changes.subscribe();
        let processor = Arc::clone(&processor);
        let evaluation = evaluation.clone();
        async move {
            let mut entity_receiver = entity_changes.lock_owned().await;
            if !keeps_built {
                reload.reload().await.map_err(worker_notification_failure)?;
            }
            let lanes = live_evaluation_lanes(&evaluation, width);
            execution.mark_running();
            loop {
                tokio::select! {
                    () = execution.cancellation().cancelled() => {
                        if let Some(lanes) = lanes {
                            let drain = EntityDrain::begin(&commits);
                            settle(&handoffs, &mut entity_receiver, |change| async {
                                lanes.lane(&change.change.event.entity_id).dispatch(change).await.map_err(evaluation_lane_stopped)
                            })
                            .await?;
                            lanes.finish().await;
                            drain.finish();
                        }
                        return Ok(());
                    }
                    received = subscription_receiver.recv() => match received {
                        Ok(_) => processor.release_superseded(),
                        Err(RecvError::Lagged(skipped)) => {
                            tracing::debug!(skipped, "notification subscription stream lagged; reloading policy cache");
                            reload.reload().await.map_err(worker_notification_failure)?;
                        }
                        Err(RecvError::Closed) => return Err(channel_closed(ChangeChannel::Subscription)),
                    },
                    received = entity_receiver.recv(), if lanes.is_some() => {
                        let Some(change) = received else {
                            // Every sender is gone, as when the tenant is torn down: the lanes still run out what they hold.
                            if let Some(lanes) = lanes {
                                lanes.finish().await;
                            }
                            return Err(channel_closed(ChangeChannel::Entity));
                        };
                        loop {
                            match subscription_receiver.try_recv() {
                                Ok(_) => processor.release_superseded(),
                                Err(TryRecvError::Lagged(skipped)) => {
                                    tracing::debug!(skipped, "notification subscription stream lagged before entity evaluation; reloading policy cache");
                                    reload.reload().await.map_err(worker_notification_failure)?;
                                }
                                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                            }
                        }
                        if let Some(lanes) = &lanes {
                            lanes.lane(&change.change.event.entity_id).dispatch(change).await.map_err(evaluation_lane_stopped)?;
                        }
                    }
                }
            }
        }
    });
    supervisor
        .register_resident(task)
        .map(drop)
        .map_err(|error| AssemblyInvariant::from(error).into())
}
