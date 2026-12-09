//! Registration of wake-triggered durable drains on a supervisor.

use crate::{drain_driver, drain_task::DrainTask, registration::TaskRegistrationError, supervisor::TaskSupervisor, wake_trigger::DrainWakeReceiver};

impl TaskSupervisor {
    /// Register and start one wake-triggered durable drain, reading its wakes from
    /// a receiver created before the task.
    ///
    /// The wake channel is built by [`wake_channel`](crate::wake_trigger::wake_channel)
    /// before registration so producers can hold the wake handle while the task
    /// is still being assembled; a wake sent in that window is retained and
    /// delivered on the task's first read.
    ///
    /// # Errors
    ///
    /// Returns [`TaskRegistrationError`] when the task name is already reserved by
    /// this supervisor.
    pub fn register_drain(&self, task: DrainTask, wake: DrainWakeReceiver) -> Result<(), TaskRegistrationError> {
        let (registration, fallback, operation) = task.into_parts();
        self.spawn_driver(&registration, |supervision| drain_driver::run(supervision, fallback, operation, wake))
    }
}
