//! Registration of long-lived resident tasks on a supervisor.

use crate::{registration::TaskRegistrationError, resident_driver, resident_task::ResidentTask, supervisor::TaskSupervisor};

impl TaskSupervisor {
    /// Register and start one long-lived resident task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskRegistrationError`] when the task name is already reserved by this supervisor.
    pub fn register_resident(&self, task: ResidentTask) -> Result<(), TaskRegistrationError> {
        let (registration, operation) = task.into_parts();
        self.spawn_driver(&registration, |supervision| resident_driver::run(supervision, operation))
    }
}
