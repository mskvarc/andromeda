//! Unbounded work, detached from whoever started it, that runs to its end and
//! that its owner waits for before it stops.
//!
//! Each work item runs on a task of its own, so dropping whoever started it
//! leaves it running. Nothing bounds how many run at once and nothing cancels
//! one: work that must not be lost, such as a hand-off of something already
//! committed, finishes. Whoever started an item may wait for that item alone,
//! and its owner waits for every item before it stops.

use tokio::task::JoinHandle;
use tokio_util::task::TaskTracker;

/// A set of detached work items its owner waits for.
///
/// Cloning yields another handle to the same set.
#[derive(Clone, Debug, Default)]
pub struct DetachedWork {
    /// The started work items.
    tasks: TaskTracker,
}

impl DetachedWork {
    /// Start `work` on a task of its own, on the Tokio runtime the caller runs
    /// on.
    ///
    /// The returned handle resolves once `work` ends, with the error the task
    /// failed with when `work` panicked; dropping it leaves `work` running.
    pub fn start<W>(&self, work: W) -> JoinHandle<W::Output>
    where
        W: Future + Send + 'static,
        W::Output: Send + 'static,
    {
        self.tasks.spawn(work)
    }

    /// Wait until no work item runs, counting those started while this waits.
    pub async fn settled(&self) {
        self.tasks.close();
        self.tasks.wait().await;
    }

    /// How many work items run.
    #[must_use]
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// Whether no work item runs.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use crate::detached_work::DetachedWork;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::{sync::oneshot, task::yield_now};

    #[tokio::test]
    async fn work_runs_on_after_its_handle_is_dropped() {
        let work = DetachedWork::default();
        let (release, released) = oneshot::channel::<()>();
        let ended = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&ended);
        drop(work.start(async move {
            released.await.ok();
            observed.store(true, Ordering::Release);
        }));
        assert_eq!(work.len(), 1);
        release.send(()).ok();
        work.settled().await;
        assert!(ended.load(Ordering::Acquire), "the work ran to its end");
        assert!(work.is_empty());
    }

    #[tokio::test]
    async fn settling_waits_for_work_started_while_it_waits() {
        let work = DetachedWork::default();
        let (release_first, first_released) = oneshot::channel::<()>();
        let (release_second, second_released) = oneshot::channel::<()>();
        let second_ended = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&second_ended);
        drop(work.start(async move {
            first_released.await.ok();
        }));
        let settled = tokio::spawn({
            let work = work.clone();
            async move { work.settled().await }
        });
        yield_now().await;
        drop(work.start(async move {
            second_released.await.ok();
            observed.store(true, Ordering::Release);
        }));
        release_first.send(()).ok();
        yield_now().await;
        assert!(!settled.is_finished(), "the second work item still runs");
        release_second.send(()).ok();
        settled.await.expect("settling ends");
        assert!(second_ended.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn the_handle_reports_work_that_panicked() {
        let work = DetachedWork::default();
        let outcome = work.start(async { panic!("the work item fails") }).await;
        assert!(outcome.is_err_and(|error| error.is_panic()));
        work.settled().await;
    }

    #[tokio::test]
    async fn settling_an_idle_set_ends_at_once() {
        DetachedWork::default().settled().await;
    }
}
