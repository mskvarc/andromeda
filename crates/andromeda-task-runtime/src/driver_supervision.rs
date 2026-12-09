//! What the supervisor hands one execution driver to run a named task under,
//! and the restart step every driver takes after a failed attempt.

use crate::{
    failure_report::FailureReport,
    lifecycle_event::{LifecycleEventKind, TaskLifecycleEvent},
    restart_policy::RestartPolicy,
    task_health::TaskHealth,
    task_name::TaskName,
    task_observer::{DriverTerminal, emit},
};
use std::{sync::Arc, time::SystemTime};
use tokio::{
    sync::{RwLock, broadcast},
    time::sleep,
};
use tokio_util::sync::CancellationToken;

/// The supervision one execution driver runs a named task under.
///
/// The five parts travel together because the restart step uses all of them at
/// once: a classified failure is recorded against the health record, weighed by
/// the restart policy, published on the lifecycle channel under the task's
/// registered name, and abandoned the moment its scope is cancelled.
pub(crate) struct DriverSupervision {
    /// Registered identity every lifecycle event is published under.
    pub(crate) name: TaskName,
    /// Restart decision applied to each classified failure.
    pub(crate) restart_policy: RestartPolicy,
    /// Task-scope cancellation the driver stops cooperatively on.
    pub(crate) cancellation: CancellationToken,
    /// Health record the supervisor observes this task through.
    pub(crate) health: Arc<RwLock<TaskHealth>>,
    /// Completion-ordered channel every lifecycle transition is published on.
    pub(crate) lifecycle: broadcast::Sender<TaskLifecycleEvent>,
}

impl DriverSupervision {
    /// Record a failed attempt and back off for the delay the restart policy
    /// gives it, returning once the next attempt may start.
    ///
    /// # Errors
    ///
    /// Returns [`DriverTerminal::Failed`] when the restart policy gives the
    /// failure no delay, and [`DriverTerminal::Cancelled`] when the task scope
    /// is cancelled before the delay ends.
    pub(crate) async fn restart_after(&self, failure: FailureReport) -> Result<(), DriverTerminal> {
        let count = self.health.write().await.failed_attempt(SystemTime::now(), &failure);
        let Some(delay) = self.restart_policy.delay(failure.class(), count) else {
            return Err(DriverTerminal::Failed(failure));
        };
        self.health.write().await.backing_off(SystemTime::now() + delay);
        emit(
            &self.lifecycle,
            TaskLifecycleEvent::new(
                self.name.clone(), // clone: restart preserves the same task identity.
                LifecycleEventKind::BackingOff {
                    class: failure.class(),
                    summary: failure.shared_summary(),
                    delay,
                },
            ),
        );
        tokio::select! {
            () = self.cancellation.cancelled() => Err(DriverTerminal::Cancelled),
            () = sleep(delay) => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        criticality::TaskCriticality,
        driver_supervision::DriverSupervision,
        failure::{FailureClass, TaskFailure},
        failure_report::FailureReport,
        lifecycle_event::{LifecycleEventKind, TaskLifecycleEvent},
        restart_policy::RestartPolicy,
        runtime_failure::RuntimeFailure,
        task_health::{TaskHealth, TaskHealthState},
        task_name::TaskName,
        task_observer::DriverTerminal,
    };
    use andromeda_retry::{growth::Growth, schedule::BackoffSchedule};
    use pretty_assertions::assert_eq;
    use std::{
        pin::pin,
        sync::Arc,
        time::{Duration, SystemTime},
    };
    use tokio::{
        sync::{
            RwLock,
            broadcast::{self, error::TryRecvError},
        },
        time::{Instant, timeout},
    };
    use tokio_util::sync::CancellationToken;

    /// A supervision whose policy restarts one transient failure after one second.
    fn supervision() -> (DriverSupervision, broadcast::Receiver<TaskLifecycleEvent>) {
        let name = TaskName::try_from("restarting").expect("a valid task name");
        let (lifecycle, events) = broadcast::channel(8);
        let supervision = DriverSupervision {
            health: Arc::new(RwLock::new(TaskHealth::registered(name.clone(), TaskCriticality::Observed))),
            name,
            restart_policy: RestartPolicy::transient(1, BackoffSchedule::new(Duration::from_secs(1), Duration::from_secs(2), Growth::Doubling)),
            cancellation: CancellationToken::new(),
            lifecycle,
        };
        (supervision, events)
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_the_policy_admits_backs_off_then_returns() {
        let (supervision, mut events) = supervision();
        let started = Instant::now();
        let earliest_deadline = SystemTime::now() + Duration::from_secs(1);
        let mut restart = pin!(supervision.restart_after(FailureReport::of(&TaskFailure::transient(RuntimeFailure::ResidentCompleted))));
        assert!(
            timeout(Duration::from_millis(999), &mut restart).await.is_err(),
            "the restart waits out its delay"
        );
        let latest_deadline = SystemTime::now() + Duration::from_secs(1);
        let snapshot = supervision.health.read().await.snapshot();
        assert_eq!(snapshot.state, TaskHealthState::BackingOff);
        assert_eq!(snapshot.consecutive_failures, 1);
        let deadline = snapshot.backoff_deadline.expect("a backing-off task has a deadline");
        assert!(
            earliest_deadline <= deadline && deadline <= latest_deadline,
            "the deadline is the delay after the failure"
        );
        let event = events.try_recv().expect("the backoff is published");
        assert_eq!(event.name, supervision.name);
        assert_eq!(
            event.kind,
            LifecycleEventKind::BackingOff {
                class: FailureClass::Transient,
                summary: Arc::from("resident task completed without cancellation"),
                delay: Duration::from_secs(1),
            }
        );
        assert_eq!(events.try_recv().err(), Some(TryRecvError::Empty));
        assert!(matches!(restart.await, Ok(())), "the restart returns once its delay ends");
        assert_eq!(started.elapsed(), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn a_failure_the_policy_refuses_ends_the_driver_as_failed() {
        let (supervision, mut events) = supervision();
        let failure = FailureReport::of(&TaskFailure::permanent(RuntimeFailure::ResidentCompleted));
        let Err(DriverTerminal::Failed(report)) = supervision.restart_after(failure.clone()).await else {
            panic!("a failure the policy gives no delay ends the driver as failed");
        };
        assert_eq!(report, failure);
        let snapshot = supervision.health.read().await.snapshot();
        assert_eq!(snapshot.state, TaskHealthState::Registered);
        assert_eq!(snapshot.consecutive_failures, 1);
        assert_eq!(snapshot.backoff_deadline, None);
        assert_eq!(events.try_recv().err(), Some(TryRecvError::Empty));
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_during_the_backoff_ends_the_driver_as_cancelled() {
        let (supervision, _) = supervision();
        let started = Instant::now();
        let mut restart = pin!(supervision.restart_after(FailureReport::of(&TaskFailure::transient(RuntimeFailure::ResidentCompleted))));
        assert!(
            timeout(Duration::from_millis(500), &mut restart).await.is_err(),
            "the restart waits out its delay"
        );
        supervision.cancellation.cancel();
        assert!(matches!(restart.await, Err(DriverTerminal::Cancelled)), "cancellation ends the backoff");
        assert_eq!(started.elapsed(), Duration::from_millis(500));
    }
}
