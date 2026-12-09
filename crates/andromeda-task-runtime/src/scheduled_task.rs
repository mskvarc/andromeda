//! Scheduled bounded task definition.

use crate::{
    control::ScheduledExecution,
    failure::TaskFailure,
    operation::{Operation, erase},
    periodic_trigger::PeriodicSchedule,
    registration::TaskRegistration,
};
use std::{error::Error, future::Future, sync::Arc};

/// Complete scheduled task definition accepted by a supervisor.
pub struct ScheduledTask {
    /// Complete metadata fixed before execution.
    registration: TaskRegistration,
    /// Periodic trigger definition.
    schedule: PeriodicSchedule,
    /// Bounded operation supplied by composition.
    operation: Arc<Operation<ScheduledExecution, ()>>,
}

impl ScheduledTask {
    /// Adapt a bounded operation into one scheduled task definition.
    pub fn new<F, Fut, E>(registration: TaskRegistration, schedule: PeriodicSchedule, operation: F) -> ScheduledTask
    where
        F: Fn(ScheduledExecution) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), TaskFailure<E>>> + Send + 'static,
        E: Error,
    {
        ScheduledTask {
            registration,
            schedule,
            operation: erase(operation),
        }
    }

    /// Decompose the task for supervisor registration.
    pub(crate) fn into_parts(self) -> (TaskRegistration, PeriodicSchedule, Arc<Operation<ScheduledExecution, ()>>) {
        (self.registration, self.schedule, self.operation)
    }
}
