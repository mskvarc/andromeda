//! Beginning a commit's transaction beside the read its writes are computed
//! from.
//!
//! A write computed from an Entity's current state reads it on a connection of
//! its own, and the transaction's `BEGIN`, with the planner settings and the
//! claim lock it carries, depends on nothing the read answers. Begun while the
//! read runs, it costs the write no exchange of its own. It begins only where
//! the pool can lend a connection at once
//! ([`IdleBegins`](andromeda_postgresql_pool::idle_begin::IdleBegins));
//! otherwise the commit begins its transaction once its writes are known.

use crate::{committer::PostgresAtomicCommitter, history_mode::CommitResponse, registration_fence_check::commit_start};
use andromeda_context_commit::{atomic_write::AtomicWrite, commit_preparation::PreparedCommit, committer::CommitFuture, registration_fence::RegistrationFence};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_ngsi_ld_lexicon::time::system_instant::SystemInstant;
use andromeda_postgresql_pool::idle_begin::IdleBegun;
use sqlx::{Postgres, Transaction};
use std::sync::Mutex;

/// How a commit's transaction opens: under the registrations its writes'
/// forwarding chose, and in the transaction begun beside the read its writes
/// were computed from where one was, which the commit's first attempt takes.
/// Every later attempt begins its own.
pub(crate) struct CommitOpening<'a> {
    /// The registrations the writes' forwarding chose.
    fence: RegistrationFence,
    /// The transaction begun early, until an attempt takes it.
    begun: Mutex<Option<IdleBegun<'a>>>,
}

impl<'a> CommitOpening<'a> {
    /// A commit under `fence` whose every attempt begins its own transaction.
    pub(crate) const fn under(fence: RegistrationFence) -> CommitOpening<'a> {
        CommitOpening {
            fence,
            begun: Mutex::new(None),
        }
    }

    /// The registrations the writes' forwarding chose.
    pub(crate) const fn fence(&self) -> RegistrationFence {
        self.fence
    }

    /// The transaction begun early, handed out once.
    pub(crate) fn take_begun(&self) -> Option<Transaction<'static, Postgres>> {
        self.begun.lock().ok().and_then(|mut begun| begun.take()).map(IdleBegun::into_transaction)
    }
}

impl PostgresAtomicCommitter {
    /// The opening of a commit under `fence`, its transaction begun before its
    /// writes are known where the pool can lend a connection at once.
    pub(super) async fn open_early(&self, fence: RegistrationFence) -> CommitOpening<'_> {
        CommitOpening {
            fence,
            begun: Mutex::new(self.early_begins.begin(&commit_start(&self.start, fence)).await),
        }
    }
}

/// A commit of [`PostgresAtomicCommitter`] made ready beside the read its
/// writes are computed from.
pub(super) struct PostgresPreparedCommit<'a> {
    /// The committer the writes go to.
    pub(super) committer: &'a PostgresAtomicCommitter,
    /// The branch the writes target.
    pub(super) target: ContextTarget,
    /// How the commit's transaction opens.
    pub(super) opening: CommitOpening<'a>,
}

impl<'a> PreparedCommit<'a> for PostgresPreparedCommit<'a> {
    fn commit(self: Box<Self>, accepted_at: SystemInstant, writes: Vec<AtomicWrite>) -> CommitFuture<'a> {
        let PostgresPreparedCommit { committer, target, opening } = *self;
        Box::pin(async move {
            committer
                .commit_fresh(&target, accepted_at, writes, CommitResponse::Synchronous, &opening)
                .await
        })
    }
}
