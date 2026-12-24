//! The runner of the steps a re-assembly test starts: each on a task of its own,
//! which a test can end as the unloading of the tenant does.

use crate::step_runner::StepRunner;
use futures::future::BoxFuture;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    spawn,
    task::{AbortHandle, yield_now},
    time::timeout,
};

/// Runs each step on a task of its own and has its caller wait for a set time.
pub(crate) struct DetachedSteps {
    /// How long a caller waits for its step.
    patience: Duration,
    /// Whether every step was ended, after which none starts.
    stopped: AtomicBool,
    /// The steps started.
    started: Mutex<Vec<AbortHandle>>,
}

impl DetachedSteps {
    /// A runner whose callers wait for a step for at most `patience`.
    pub(crate) const fn new(patience: Duration) -> DetachedSteps {
        DetachedSteps {
            patience,
            stopped: AtomicBool::new(false),
            started: Mutex::new(Vec::new()),
        }
    }

    /// End every step where it stands, and wait until none runs.
    pub(crate) async fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.started.lock().expect("the steps are never poisoned").iter().for_each(AbortHandle::abort);
        self.ended().await;
    }

    /// Wait until no step runs, those another step started among them.
    pub(crate) async fn ended(&self) {
        while !self.started.lock().expect("the steps are never poisoned").iter().all(AbortHandle::is_finished) {
            yield_now().await;
        }
    }
}

impl StepRunner for DetachedSteps {
    fn run<'runner>(&'runner self, step: BoxFuture<'static, ()>) -> BoxFuture<'runner, ()> {
        Box::pin(async move {
            if self.stopped.load(Ordering::SeqCst) {
                return;
            }
            let running = spawn(step);
            self.started.lock().expect("the steps are never poisoned").push(running.abort_handle());
            if let Ok(ended) = timeout(self.patience, running).await {
                assert!(ended.is_ok_and(|()| true) || self.stopped.load(Ordering::SeqCst), "a step panicked");
            }
        })
    }
}
