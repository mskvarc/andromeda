//! Detached work that whoever started it waits for only so long, and that its
//! owner ends before it stops.
//!
//! It suits work that nothing is lost by ending, since what it is to do is
//! recorded before it starts: a request is answered while the work goes on, and
//! a shutdown does not wait for a peer that does not answer. Work that must not
//! be lost is [`DetachedWork`], which runs to its end.

use crate::detached_work::DetachedWork;
use std::time::Duration;
use tokio::{task::JoinError, time::timeout};
use tokio_util::sync::CancellationToken;

/// How far work had come when whoever waited for it went on.
#[derive(Debug)]
pub enum WaitedWork {
    /// It ran to its end.
    Ended,
    /// Its owner stopped, which ended it where it stood or before it started.
    Stopped,
    /// It goes on running.
    Outlasting,
    /// It panicked.
    Panicked(JoinError),
}

/// A set of detached work items its owner ends.
///
/// Cloning yields another handle to the same set.
#[derive(Clone, Debug, Default)]
pub struct StoppableWork {
    /// The started work items.
    work: DetachedWork,
    /// Ends the items under way, and every later one before it starts.
    stopping: CancellationToken,
}

impl StoppableWork {
    /// Start `work` on a task of its own, on the Tokio runtime the caller runs
    /// on, and wait for its end for at most `patience`.
    ///
    /// Dropping the returned future leaves `work` running.
    pub async fn run<W>(&self, work: W, patience: Duration) -> WaitedWork
    where
        W: Future<Output = ()> + Send + 'static,
    {
        let running = self.work.start(self.stopping.clone().run_until_cancelled_owned(work));
        match timeout(patience, running).await {
            Ok(Ok(Some(()))) => WaitedWork::Ended,
            Ok(Ok(None)) => WaitedWork::Stopped,
            Ok(Err(failure)) => WaitedWork::Panicked(failure),
            Err(_elapsed) => WaitedWork::Outlasting,
        }
    }

    /// End every item where it stands and wait until none runs. Every item
    /// started after it ends before it does anything.
    pub async fn stop(&self) {
        self.stopping.cancel();
        self.work.settled().await;
    }
}

#[cfg(test)]
mod tests {
    use crate::stoppable_work::{StoppableWork, WaitedWork};
    use std::{
        future::pending,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    use tokio::sync::oneshot;

    /// The patience of whoever waits for the work, which the paused clock of a
    /// test ends as soon as nothing else runs.
    const PATIENCE: Duration = Duration::from_secs(1);

    #[tokio::test(start_paused = true)]
    async fn work_outlasts_the_patience_of_whoever_started_it() {
        let work = StoppableWork::default();
        let (release, released) = oneshot::channel::<()>();
        let ended = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&ended);

        let waited = work
            .run(
                async move {
                    released.await.ok();
                    observed.store(true, Ordering::Release);
                },
                PATIENCE,
            )
            .await;
        assert!(matches!(waited, WaitedWork::Outlasting), "{waited:?}");

        release.send(()).ok();
        work.work.settled().await;
        assert!(ended.load(Ordering::Acquire), "the work ran to its end");
    }

    #[tokio::test]
    async fn work_that_ends_in_time_is_waited_for() {
        let waited = StoppableWork::default().run(async {}, PATIENCE).await;
        assert!(matches!(waited, WaitedWork::Ended), "{waited:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_ends_work_under_way_and_starts_no_other() {
        let work = StoppableWork::default();
        let waited = work.run(pending(), PATIENCE).await;
        assert!(matches!(waited, WaitedWork::Outlasting), "{waited:?}");

        work.stop().await;

        let ran = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&ran);
        let waited = work.run(async move { observed.store(true, Ordering::Release) }, PATIENCE).await;
        assert!(matches!(waited, WaitedWork::Stopped), "{waited:?}");
        assert!(!ran.load(Ordering::Acquire), "nothing starts after the stop");
    }

    #[tokio::test]
    async fn work_that_panics_is_reported() {
        let waited = StoppableWork::default().run(async { panic!("the work fails") }, PATIENCE).await;
        assert!(matches!(waited, WaitedWork::Panicked(_)), "{waited:?}");
    }
}
