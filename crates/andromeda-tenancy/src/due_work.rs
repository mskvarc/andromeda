//! Whether the work a runtime was loaded for has run.
//!
//! A tenant loaded for due work keeps its place for its woken lifetime, so its
//! work runs before anything unloads it. Most of that work takes far less than
//! the lifetime, and while every place is taken the rest of the lifetime holds
//! the place for nothing. The cache asks such a runtime whether its work has
//! run, and a runtime that answers it has gives up its place to the next due
//! tenant. Only the runtime can answer: what the work is, and where it is
//! read, is the composition's.
//!
//! A runtime also knows what its tenant owes next, as it reads it for its own
//! background work. The cache asks it before letting a runtime go, so the
//! tenant's next wake is recorded over the runtime's own connections, or from
//! memory, rather than over a probe's.

use crate::pending_work::PendingWork;
use async_trait::async_trait;

/// Whether the work a runtime owes has run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueWork {
    /// Something the tenant owes is due now, the runtime holds a change it has
    /// not acted on, or the answer could not be read.
    Outstanding,
    /// Nothing the tenant owes is due now, and the runtime holds no change it
    /// has not acted on.
    Drained,
}

/// Reads what one loaded runtime's tenant owes.
#[async_trait]
pub trait DueWorkSource: Send + Sync + 'static {
    /// Whether the runtime's due work has run, read now.
    ///
    /// A read that fails answers [`DueWork::Outstanding`]: a runtime is never
    /// unloaded early on an answer nobody could read.
    #[must_use = "a due-work read must be awaited"]
    async fn due_work(&self) -> DueWork;

    /// What the tenant owes as the runtime last read it, when nothing has
    /// changed since that read, answered from memory; `None` when only a fresh
    /// read can say.
    ///
    /// Asked once the runtime has shut down, when a delivery it had in flight
    /// has committed or changed what it read, so the tenant's next wake is
    /// recorded without another connection to its database.
    fn settled_work(&self) -> Option<PendingWork> {
        None
    }

    /// What the tenant owes, read as the runtime reads it for its own
    /// background work: from its last read when nothing has changed since,
    /// else afresh over the runtime's own connections; `None` when the runtime
    /// cannot say and the tenant's database is to be probed.
    #[must_use = "a pending-work read must be awaited"]
    async fn pending_work(&self) -> Option<PendingWork> {
        None
    }
}
