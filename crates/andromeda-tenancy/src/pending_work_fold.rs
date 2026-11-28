//! The earliest work a tenant has due across every store that owes it some.
//!
//! Each store answers for the work it owns: the context store for its queues,
//! expiries and periodic notifications, the temporal store for the history its
//! sweeps convert and age out. The wake loop needs one instant, so a probe asks
//! the stores in order and folds their answers into the earliest.
//!
//! A store that finds the database gone or its schema not migrated ends the
//! probe: the tenant is cleared or left to its standing whatever the others
//! would say, and a later store is never sent to read a schema an earlier one
//! refused. A known due instant outranks a store that could not answer, since
//! the tenant loaded for it runs every sweep, the unanswered store's included.
//! Only when no store has work due does a backpressure or fault answer reach
//! the wake loop, which retries it.

use crate::pending_work::{PendingWork, PendingWorkError};
use std::time::SystemTime;

/// The answers folded so far.
#[derive(Debug, Default)]
enum Folded {
    /// No store answered with work due, and none failed.
    #[default]
    Nothing,
    /// The earliest instant a store answered work is due at.
    Due(SystemTime),
    /// No store answered with work due, and this one could not answer.
    Unanswered(PendingWorkError),
}

/// The stores' answers about one tenant, folded into the earliest work due;
/// before any answer, nothing is due.
#[derive(Debug, Default)]
pub struct PendingWorkFold(Folded);

impl PendingWorkFold {
    /// Take in one store's answer.
    ///
    /// # Errors
    ///
    /// Returns the answer itself when it is [`PendingWorkError::DatabaseGone`]
    /// or [`PendingWorkError::Unmigrated`]: the probe ends there, and no later
    /// store is asked.
    pub fn with(self, answer: Result<PendingWork, PendingWorkError>) -> Result<PendingWorkFold, PendingWorkError> {
        let folded = match (self.0, answer) {
            (_, Err(ended @ (PendingWorkError::DatabaseGone { .. } | PendingWorkError::Unmigrated { .. }))) => return Err(ended),
            (Folded::Due(held), Ok(PendingWork::DueAt(due))) => Folded::Due(held.min(due)),
            (Folded::Nothing | Folded::Unanswered(_), Ok(PendingWork::DueAt(due))) => Folded::Due(due),
            (due @ Folded::Due(_), Ok(PendingWork::None) | Err(PendingWorkError::Saturated { .. } | PendingWorkError::ProbeFailed { .. })) => due,
            (Folded::Nothing, Err(unanswered @ (PendingWorkError::Saturated { .. } | PendingWorkError::ProbeFailed { .. }))) => Folded::Unanswered(unanswered),
            (folded @ (Folded::Nothing | Folded::Unanswered(_)), Ok(PendingWork::None))
            | (folded @ Folded::Unanswered(_), Err(PendingWorkError::Saturated { .. } | PendingWorkError::ProbeFailed { .. })) => folded,
        };
        Ok(PendingWorkFold(folded))
    }

    /// The tenant's earliest work due, as every answer taken in puts it.
    ///
    /// # Errors
    ///
    /// Returns the first answer that could not be read when no store answered
    /// with work due.
    pub fn answer(self) -> Result<PendingWork, PendingWorkError> {
        match self.0 {
            Folded::Nothing => Ok(PendingWork::None),
            Folded::Due(due) => Ok(PendingWork::DueAt(due)),
            Folded::Unanswered(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        pending_work::{PendingWork, PendingWorkError},
        pending_work_fold::PendingWorkFold,
    };
    use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
    use andromeda_persistence_failure::persistence_failure::PersistenceFailure;
    use pretty_assertions::assert_eq;
    use std::time::{Duration, SystemTime};

    /// The answer a store gives.
    #[derive(Clone, Copy)]
    enum Answer {
        /// Nothing due.
        Nothing,
        /// Due this many seconds after the epoch.
        DueAt(u64),
        /// The probe connection was saturated.
        Saturated,
        /// The read failed.
        Failed,
        /// The schema is not migrated.
        Unmigrated,
        /// The database is gone.
        Gone,
    }

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn answered(answer: Answer) -> Result<PendingWork, PendingWorkError> {
        let database = TenantDatabaseName::from("andromeda_tenant_t1".to_owned());
        match answer {
            Answer::Nothing => Ok(PendingWork::None),
            Answer::DueAt(seconds) => Ok(PendingWork::DueAt(at(seconds))),
            Answer::Saturated => Err(PendingWorkError::Saturated { database }),
            Answer::Failed => Err(PendingWorkError::ProbeFailed {
                database,
                cause: PersistenceFailure::ContractBroken,
            }),
            Answer::Unmigrated => Err(PendingWorkError::Unmigrated { database }),
            Answer::Gone => Err(PendingWorkError::DatabaseGone { database }),
        }
    }

    fn fold(answers: &[Answer]) -> Result<PendingWork, PendingWorkError> {
        answers
            .iter()
            .try_fold(PendingWorkFold::default(), |fold, answer| fold.with(answered(*answer)))?
            .answer()
    }

    #[test]
    fn the_earliest_due_instant_of_every_store_is_the_tenant_s() {
        assert_eq!(
            fold(&[Answer::DueAt(500), Answer::Nothing, Answer::DueAt(200)]).ok(),
            Some(PendingWork::DueAt(at(200)))
        );
    }

    #[test]
    fn no_store_with_work_due_leaves_the_tenant_with_none() {
        assert_eq!(fold(&[Answer::Nothing, Answer::Nothing]).ok(), Some(PendingWork::None));
        assert_eq!(fold(&[]).ok(), Some(PendingWork::None));
    }

    #[test]
    fn a_gone_database_or_unmigrated_schema_ends_the_probe_whatever_the_others_answer() {
        assert!(matches!(
            PendingWorkFold::default().with(answered(Answer::Unmigrated)),
            Err(PendingWorkError::Unmigrated { .. })
        ));
        assert!(matches!(
            PendingWorkFold::default().with(answered(Answer::Gone)),
            Err(PendingWorkError::DatabaseGone { .. })
        ));
        assert!(matches!(fold(&[Answer::DueAt(100), Answer::Gone]), Err(PendingWorkError::DatabaseGone { .. })));
    }

    #[test]
    fn a_known_due_instant_outranks_a_store_that_could_not_answer() {
        assert_eq!(fold(&[Answer::DueAt(300), Answer::Failed]).ok(), Some(PendingWork::DueAt(at(300))));
        assert_eq!(fold(&[Answer::Saturated, Answer::DueAt(300)]).ok(), Some(PendingWork::DueAt(at(300))));
    }

    #[test]
    fn a_store_that_could_not_answer_is_retried_when_nothing_else_is_due() {
        assert!(matches!(fold(&[Answer::Nothing, Answer::Saturated]), Err(PendingWorkError::Saturated { .. })));
        assert!(matches!(fold(&[Answer::Failed, Answer::Saturated]), Err(PendingWorkError::ProbeFailed { .. })));
    }
}
