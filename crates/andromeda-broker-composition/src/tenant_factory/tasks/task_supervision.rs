//! What a tenant's runtime stops, and waits for, once it is unloaded.

use crate::{
    event::{entity_change_sink::QueuedEntityChangeSink, registration_change_sink::QueuedRegistrationChangeSink},
    tenant_factory::subscription_steps::SubscriptionSteps,
};
use andromeda_notification::pending_change::PendingCommits;
use andromeda_task_runtime::{detached_work::DetachedWork, supervisor::TaskSupervisor};
use std::sync::Arc;

/// Handles needed to stop the complete tenant worker set.
pub(in crate::tenant_factory) struct TaskSupervision {
    /// The tasks finishing the hand-off of committed changes to notification
    /// evaluation, which the runtime waits for after its tasks stop.
    pub(in crate::tenant_factory) handoffs: Vec<DetachedWork>,
    /// The steps reaching the context sources with subscription copies, which the
    /// runtime ends after its tasks stop.
    pub(in crate::tenant_factory) subscription_steps: SubscriptionSteps,
    /// The committed changes handed to live evaluation and not yet evaluated,
    /// which the runtime cache reads to spare a tenant with a backlog.
    pub(in crate::tenant_factory) commits: Arc<PendingCommits>,
    /// Supervisor of the tenant's registered tasks, shut down first.
    pub(in crate::tenant_factory) task_supervisor: TaskSupervisor,
}

impl TaskSupervision {
    /// Gather what stops the tenant's tasks with the sinks they read from and the
    /// steps of its subscriptions.
    pub(super) fn new(
        task_supervisor: TaskSupervisor,
        entity: &QueuedEntityChangeSink,
        registration: &QueuedRegistrationChangeSink,
        subscription_steps: SubscriptionSteps,
    ) -> TaskSupervision {
        TaskSupervision {
            handoffs: vec![entity.handoffs().clone(), registration.handoffs().clone()],
            subscription_steps,
            commits: Arc::clone(entity.commits()),
            task_supervisor,
        }
    }
}
