//! Whether a resident tenant's due work has run, for a cache with every place
//! taken that asks the runtimes it loaded for due work.
//!
//! The answer is the background pacer's, from the obligation read its timers
//! share or a fresh one: work is outstanding while anything the tenant owes is
//! due now, while a change it accepted still waits for live evaluation, and
//! whenever the read fails. What the tenant owes next comes from the same
//! verdict, and only while no accepted change waits: what such a change will
//! queue, no read has seen yet.

use crate::tenant_factory::{background_pacer::BackgroundPacer, pacer_verdict::Owed};
use andromeda_notification::pending_change::PendingCommits;
use andromeda_tenancy::{
    due_work::{DueWork, DueWorkSource},
    pending_work::PendingWork,
};
use async_trait::async_trait;
use std::sync::Arc;

/// A tenant's due work, read from its obligations and its pending commits.
pub(super) struct TenantDueWork {
    /// The tenant's pacer, whose verdict says what is due.
    pacer: Arc<BackgroundPacer>,
    /// The committed changes handed to live evaluation and not yet evaluated.
    commits: Arc<PendingCommits>,
}

impl TenantDueWork {
    /// The due work of a tenant whose obligations `pacer` reads and whose
    /// pending changes `commits` holds.
    pub(super) const fn new(pacer: Arc<BackgroundPacer>, commits: Arc<PendingCommits>) -> TenantDueWork {
        TenantDueWork { pacer, commits }
    }
}

#[async_trait]
impl DueWorkSource for TenantDueWork {
    async fn due_work(&self) -> DueWork {
        if self.commits.count() > 0 {
            return DueWork::Outstanding;
        }
        match self.pacer.owed_now().await {
            Owed::DueNow | Owed::Unread => DueWork::Outstanding,
            Owed::NothingDue => DueWork::Drained,
        }
    }

    fn settled_work(&self) -> Option<PendingWork> {
        match self.commits.count() {
            0 => self.pacer.settled_work(),
            _ => None,
        }
    }

    async fn pending_work(&self) -> Option<PendingWork> {
        match self.commits.count() {
            0 => self.pacer.pending_work().await,
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::tenant_factory::{
        background_pacer::BackgroundPacer,
        due_work_check::TenantDueWork,
        held_change_fixture::committed_change,
        obligation_source::{DueObligations, Obligation, ObligationReadError, ObligationSource},
    };
    use andromeda_notification::pending_change::PendingCommits;
    use andromeda_tenancy::{
        due_work::{DueWork, DueWorkSource},
        pending_work::PendingWork,
    };
    use async_trait::async_trait;
    use pretty_assertions::assert_eq;
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    /// What the scripted obligations answer.
    #[derive(Clone, Copy)]
    enum Earliest {
        /// Due this long ago.
        Past(Duration),
        /// Due this long ahead.
        Ahead(Duration),
        /// Nothing outstanding.
        Nothing,
        /// The read fails.
        Failing,
    }

    /// Obligations answering one scripted earliest instant.
    struct Scripted(Earliest);

    #[async_trait]
    impl ObligationSource for Scripted {
        async fn due_obligations(&self) -> Result<DueObligations, ObligationReadError> {
            match self.0 {
                Earliest::Past(ago) => Ok(DueObligations::only(Obligation::EntityExpiry, SystemTime::now() - ago)),
                Earliest::Ahead(ahead) => Ok(DueObligations::only(Obligation::NotificationDelivery, SystemTime::now() + ahead)),
                Earliest::Nothing => Ok(DueObligations::default()),
                Earliest::Failing => Err(ObligationReadError::History(sqlx::Error::RowNotFound)),
            }
        }
    }

    fn due_work(earliest: Earliest, commits: &Arc<PendingCommits>) -> TenantDueWork {
        let pacer = BackgroundPacer::new(Duration::from_secs(5), Arc::new(Scripted(earliest)));
        TenantDueWork::new(Arc::new(pacer), Arc::clone(commits))
    }

    #[tokio::test]
    async fn work_due_now_is_outstanding() {
        let commits = Arc::new(PendingCommits::default());
        assert_eq!(
            due_work(Earliest::Past(Duration::from_secs(1)), &commits).due_work().await,
            DueWork::Outstanding
        );
    }

    #[tokio::test]
    async fn work_due_only_ahead_or_none_at_all_is_drained() {
        let commits = Arc::new(PendingCommits::default());
        assert_eq!(due_work(Earliest::Ahead(Duration::from_secs(30)), &commits).due_work().await, DueWork::Drained);
        assert_eq!(due_work(Earliest::Nothing, &commits).due_work().await, DueWork::Drained);
    }

    #[tokio::test]
    async fn a_change_still_waiting_for_live_evaluation_is_outstanding_whatever_the_obligations() {
        let commits = Arc::new(PendingCommits::default());
        let held = commits.hold(committed_change());
        assert_eq!(due_work(Earliest::Nothing, &commits).due_work().await, DueWork::Outstanding);
        drop(held);
        assert_eq!(due_work(Earliest::Nothing, &commits).due_work().await, DueWork::Drained);
    }

    #[tokio::test]
    async fn what_the_tenant_owes_next_is_read_once_and_then_answered_from_memory() {
        let commits = Arc::new(PendingCommits::default());
        let source = due_work(Earliest::Ahead(Duration::from_secs(30)), &commits);
        assert_eq!(source.settled_work(), None, "nothing was read yet");

        let read = source.pending_work().await;

        assert!(matches!(read, Some(PendingWork::DueAt(_))), "{read:?}");
        assert_eq!(source.settled_work(), read);
        assert_eq!(due_work(Earliest::Nothing, &commits).pending_work().await, Some(PendingWork::None));
    }

    #[tokio::test]
    async fn what_the_tenant_owes_is_unknown_while_a_change_waits_or_when_the_read_fails() {
        let commits = Arc::new(PendingCommits::default());
        assert_eq!(due_work(Earliest::Failing, &commits).pending_work().await, None);
        let held = commits.hold(committed_change());
        let source = due_work(Earliest::Nothing, &commits);
        assert_eq!(source.pending_work().await, None);
        assert_eq!(source.settled_work(), None);
        drop(held);
    }

    #[tokio::test]
    async fn an_obligation_read_that_fails_is_outstanding() {
        let commits = Arc::new(PendingCommits::default());
        assert_eq!(due_work(Earliest::Failing, &commits).due_work().await, DueWork::Outstanding);
    }
}
