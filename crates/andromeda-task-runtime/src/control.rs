//! The context each scheduled, drain and resident execution receives.

use crate::pass_wakes::PassWakes;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

/// Context supplied to one bounded scheduled execution.
#[derive(Clone, Debug)]
pub struct ScheduledExecution {
    /// Task-local cooperative cancellation.
    cancellation: CancellationToken,
    /// Fixed wall-clock instant for the bounded execution.
    cutoff: SystemTime,
}

/// What set a durable drain pass in motion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrainCause {
    /// An edge wake from a producer that just enqueued work.
    Wake,
    /// The previous pass reported that work may remain.
    Continuation,
    /// The fallback timer: no producer asked for this pass, it recovers a
    /// missed wake or serves work that became due with time.
    Fallback,
    /// The sleep the previous pass asked for ended: that pass reported the
    /// instant its next work falls due, and the instant has come.
    Due,
}

/// Context supplied to one bounded durable drain execution.
#[derive(Clone, Debug)]
pub struct DrainExecution {
    /// Task-local cooperative cancellation.
    cancellation: CancellationToken,
    /// Fixed wall-clock instant for the bounded claim-and-process pass.
    cutoff: SystemTime,
    /// What set this pass in motion.
    cause: DrainCause,
    /// The wakes that reach the drain while this pass runs.
    wakes: PassWakes,
}

impl DrainExecution {
    /// Construct one drain execution context.
    pub(crate) const fn new(cancellation: CancellationToken, cutoff: SystemTime, cause: DrainCause, wakes: PassWakes) -> DrainExecution {
        DrainExecution {
            cancellation,
            cutoff,
            cause,
            wakes,
        }
    }

    /// What set this pass in motion.
    #[must_use]
    pub const fn cause(&self) -> DrainCause {
        self.cause
    }

    /// Return the cancellation token for cooperative active shutdown.
    #[must_use]
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Return the wall-clock cutoff fixed for this bounded pass.
    #[must_use]
    pub const fn cutoff(&self) -> SystemTime {
        self.cutoff
    }

    /// Return the wakes that reach the drain while this pass runs. A pass
    /// that takes none in is followed by a pass of its own for each.
    #[must_use]
    pub const fn wakes(&self) -> &PassWakes {
        &self.wakes
    }
}

impl ScheduledExecution {
    /// Construct one scheduled execution context.
    pub(crate) const fn new(cancellation: CancellationToken, cutoff: SystemTime) -> ScheduledExecution {
        ScheduledExecution { cancellation, cutoff }
    }

    /// Return the cancellation token for cooperative active shutdown.
    #[must_use]
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Return the wall-clock cutoff fixed for this execution.
    #[must_use]
    pub const fn cutoff(&self) -> SystemTime {
        self.cutoff
    }
}

/// Context supplied to one resident execution attempt.
#[derive(Clone, Debug)]
pub struct ResidentExecution {
    /// Task-local cooperative cancellation.
    cancellation: CancellationToken,
    /// One-shot transition from startup into resident running state.
    readiness: Arc<ResidentReadiness>,
}

impl ResidentExecution {
    /// Construct one resident execution context.
    pub(crate) const fn new(cancellation: CancellationToken, readiness: Arc<ResidentReadiness>) -> ResidentExecution {
        ResidentExecution { cancellation, readiness }
    }

    /// Return the cancellation token for cooperative shutdown.
    #[must_use]
    pub const fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    /// Report that startup work completed and the resident resource is running.
    pub fn mark_running(&self) {
        self.readiness.running.store(true, Ordering::Release);
        self.readiness.changed.notify_waiters();
    }
}

/// One resident attempt's explicit transition into running state.
#[derive(Debug, Default)]
pub(crate) struct ResidentReadiness {
    /// Whether readiness has been reported.
    running: AtomicBool,
    /// Notification waking the supervising driver.
    changed: Notify,
}

impl ResidentReadiness {
    /// Return whether the operation reported its running transition.
    pub(crate) fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    /// Wait until the operation reports that its resident resource is running.
    pub(crate) async fn wait(&self) {
        loop {
            let notified = self.changed.notified();
            if self.is_running() {
                return;
            }
            notified.await;
        }
    }
}
