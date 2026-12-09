//! Resident task definition for long-lived asynchronous processing.

use crate::{
    control::ResidentExecution,
    failure::TaskFailure,
    operation::{Operation, erase},
    registration::TaskRegistration,
};
use std::{error::Error, future::Future, sync::Arc};

/// Complete resident task definition accepted by a supervisor.
pub struct ResidentTask {
    /// Complete metadata fixed before execution.
    registration: TaskRegistration,
    /// Long-lived operation supplied by composition.
    operation: Arc<Operation<ResidentExecution, ()>>,
}

impl ResidentTask {
    /// Adapt a long-lived operation into one resident task definition.
    pub fn new<F, Fut, E>(registration: TaskRegistration, operation: F) -> ResidentTask
    where
        F: Fn(ResidentExecution) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), TaskFailure<E>>> + Send + 'static,
        E: Error,
    {
        ResidentTask {
            registration,
            operation: erase(operation),
        }
    }

    /// Decompose the task for supervisor registration.
    pub(crate) fn into_parts(self) -> (TaskRegistration, Arc<Operation<ResidentExecution, ()>>) {
        (self.registration, self.operation)
    }
}
