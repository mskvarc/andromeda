//! Restart mechanics for long-lived resident tasks.

use crate::{
    control::{ResidentExecution, ResidentReadiness},
    driver_supervision::DriverSupervision,
    failure::TaskFailure,
    failure_report::FailureReport,
    lifecycle_event::{LifecycleEventKind, TaskLifecycleEvent},
    operation::Operation,
    runtime_failure::RuntimeFailure,
    task_observer::{DriverTerminal, emit},
};
use std::{sync::Arc, time::SystemTime};

/// Execute a resident operation, treating unrequested completion as an unexpected transient exit.
pub(crate) async fn run(supervision: DriverSupervision, operation: Arc<Operation<ResidentExecution, ()>>) -> DriverTerminal {
    let DriverSupervision {
        name,
        cancellation,
        health,
        lifecycle,
        ..
    } = &supervision;
    loop {
        health.write().await.running(SystemTime::now());
        emit(lifecycle, TaskLifecycleEvent::new(name.clone(), LifecycleEventKind::Started)); // clone: restart attempts retain one stable task identity.
        let readiness = Arc::new(ResidentReadiness::default());
        let execution = ResidentExecution::new(cancellation.clone(), Arc::clone(&readiness));
        let attempt = operation(execution);
        tokio::pin!(attempt);
        let (result, running_recorded) = tokio::select! {
            biased;
            () = readiness.wait() => {
                health.write().await.resident_running(SystemTime::now());
                (attempt.await, true)
            }
            result = &mut attempt => (result, false),
        };
        if !running_recorded && readiness.is_running() {
            health.write().await.resident_running(SystemTime::now());
        }
        if cancellation.is_cancelled() {
            return DriverTerminal::Cancelled;
        }
        let failure = match result {
            Ok(()) => FailureReport::of(&TaskFailure::transient(RuntimeFailure::ResidentCompleted)),
            Err(failure) => failure,
        };
        if let Err(terminal) = supervision.restart_after(failure).await {
            return terminal;
        }
    }
}
