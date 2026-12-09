//! Sequential execution mechanics for periodic bounded tasks.

use crate::{
    bounded_driver,
    control::ScheduledExecution,
    driver_supervision::DriverSupervision,
    periodic_trigger::PeriodicSchedule,
    scheduled_task::ScheduledOperation,
    task_observer::DriverTerminal,
};
use std::{sync::Arc, time::SystemTime};

/// Execute periodic triggers sequentially until cancelled.
pub(crate) async fn run(supervision: DriverSupervision, schedule: PeriodicSchedule, operation: Arc<ScheduledOperation>) -> DriverTerminal {
    supervision.health.write().await.running(SystemTime::now());
    let cancellation = &supervision.cancellation;
    let mut interval = schedule.interval(&supervision.name);
    loop {
        tokio::select! {
            biased;
            () = cancellation.cancelled() => return DriverTerminal::Cancelled,
            _ = interval.tick() => {}
        }
        let result = bounded_driver::execute(&supervision, || {
            let execution = ScheduledExecution::new(cancellation.clone(), SystemTime::now());
            operation(execution)
        })
        .await;
        match result {
            Ok(()) => {}
            Err(terminal) => return terminal,
        }
    }
}
