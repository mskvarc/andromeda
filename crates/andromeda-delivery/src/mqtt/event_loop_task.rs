//! The spawned task that drives one broker connection's event loop.
//!
//! Closing a connection asks the event loop to write a DISCONNECT and waits a
//! bounded time for the task to end, and an abort ends it at once. Both are
//! read from one signal, which fires once the task's future is gone, whether
//! it returned or was aborted.

use std::future::Future;
use tokio_util::{sync::CancellationToken, task::AbortOnDrop};

/// One connection's event loop, running on the runtime until it returns or is
/// aborted. Dropping the handle aborts it, so the task never outlives its
/// connection.
#[derive(Debug)]
pub struct EventLoopTask {
    /// Aborts the task on request, and when dropped.
    task: AbortOnDrop,
    /// Cancelled once the task's future has been dropped, whether it ran to
    /// its end or was aborted.
    ended: CancellationToken,
}

impl EventLoopTask {
    /// Run `event_loop` on the current runtime.
    pub fn start<F>(event_loop: F) -> EventLoopTask
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let ended = CancellationToken::new();
        let signal = ended.clone().drop_guard();
        // The guard lives in the task's future, so it fires whether the future
        // completes or the runtime drops it on an abort.
        let task = tokio::spawn(async move {
            event_loop.await;
            drop(signal);
        });
        EventLoopTask {
            task: AbortOnDrop::new(task.abort_handle()),
            ended,
        }
    }

    /// Stop the task: one that is not running ends at once, and one that is
    /// ends at its next suspension point.
    pub fn abort(&self) {
        self.task.abort();
    }

    /// Resolves once the task has ended, whether it returned or was aborted.
    pub async fn ended(&self) {
        self.ended.cancelled().await;
    }
}

#[cfg(test)]
mod tests {
    use crate::mqtt::event_loop_task::EventLoopTask;
    use std::{future::pending, time::Duration};
    use tokio::{sync::oneshot, time::timeout};

    const PROMPTLY: Duration = Duration::from_secs(1);

    #[tokio::test]
    async fn a_task_that_returns_has_ended() {
        let (finish, finished) = oneshot::channel::<()>();
        let task = EventLoopTask::start(async move {
            finished.await.expect("the test finishes the task");
        });

        assert!(timeout(Duration::from_millis(50), task.ended()).await.is_err(), "the task is still running");
        finish.send(()).expect("the task is waiting");
        timeout(PROMPTLY, task.ended()).await.expect("the task has returned");
    }

    #[tokio::test]
    async fn an_aborted_task_that_never_returns_has_ended() {
        let task = EventLoopTask::start(pending());

        task.abort();

        timeout(PROMPTLY, task.ended()).await.expect("the abort ended the task");
    }

    #[tokio::test]
    async fn dropping_the_handle_aborts_the_task() {
        let (dropped, observed) = oneshot::channel::<()>();
        let task = EventLoopTask::start(async move {
            pending::<()>().await;
            drop(dropped);
        });

        drop(task);

        let outcome = timeout(PROMPTLY, observed).await.expect("the task's future was dropped");
        assert!(outcome.is_err(), "the future dropped its sender without sending");
    }
}
