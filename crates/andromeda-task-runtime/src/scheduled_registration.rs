//! Registration of periodic bounded tasks on a supervisor.

use crate::{registration::TaskRegistrationError, scheduled_driver, scheduled_task::ScheduledTask, supervisor::TaskSupervisor};

impl TaskSupervisor {
    /// Register and start one periodic bounded task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskRegistrationError`] when the task name is already reserved by this supervisor.
    pub fn register_scheduled(&self, task: ScheduledTask) -> Result<(), TaskRegistrationError> {
        let (registration, schedule, operation) = task.into_parts();
        // Spread this scope's tasks: the seed distinguishes them from the same
        // task in other scopes, and a scope with a default fills in a spread for
        // any task that chose none. The process scope leaves both zero, so its
        // singleton tasks keep their exact cadence.
        let schedule = schedule.seeded(self.inner.scope_seed).with_default_jitter(self.inner.scope_default_jitter);
        self.spawn_driver(&registration, |supervision| scheduled_driver::run(supervision, schedule, operation))
    }
}
