//! Where a holder's connection came from: a planned session, an idle
//! connection of the pool, or one the pool probed or opened.
//!
//! The origin decides how a planned statement's planning is put in force and
//! what a failure of the holder's exchange, a statement or a `BEGIN`, means. A
//! planned session carries the planning itself; any other connection sets it
//! in a transaction when the planning sets anything. A connection taken
//! without the probe an acquire runs may have been lost while it sat idle, so
//! a failure saying the connection itself ended is that loss and the exchange
//! runs once more on a probed connection. A probed connection was live when
//! the holder took it, so its failure is the exchange's.

use crate::store_unavailability::is_connection_lost;
use andromeda_postgresql_seaquery::{statement_planning::StatementPlanning, transaction::TransactionStart};

/// Where a holder's connection came from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConnectionOrigin {
    /// An idle planned session, opened with the statement's planning in force
    /// and taken without the probe an acquire runs.
    PlannedSession,
    /// An idle connection of the pool, taken without the probe an acquire
    /// runs.
    IdlePool,
    /// A connection the pool probed as it handed it out, or opened for the
    /// holder.
    Probed,
}

/// What an exchange, a statement or a `BEGIN`, does once it failed on its
/// connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FailedStatement {
    /// The connection was lost before the exchange could be answered, so the
    /// exchange runs once more on a probed connection.
    RunsAgain,
    /// The failure is returned as it is.
    Returned,
}

impl ConnectionOrigin {
    /// The transaction a statement planned `planning` runs in on a connection
    /// from here; `None` on a planned session, whose session carries the
    /// planning, and wherever the planning sets nothing.
    pub(crate) fn transaction(self, planning: StatementPlanning) -> Option<TransactionStart> {
        match self {
            ConnectionOrigin::PlannedSession => None,
            ConnectionOrigin::IdlePool | ConnectionOrigin::Probed => planning.transaction(),
        }
    }

    /// What an exchange that failed with `error` on a connection from here
    /// does next: it runs again only when the connection was taken without
    /// the probe and `error` says the connection itself was lost
    /// ([`is_connection_lost`]).
    pub(crate) fn after_failure(self, error: &sqlx::Error) -> FailedStatement {
        match self {
            ConnectionOrigin::PlannedSession | ConnectionOrigin::IdlePool if is_connection_lost(error) => FailedStatement::RunsAgain,
            ConnectionOrigin::PlannedSession | ConnectionOrigin::IdlePool | ConnectionOrigin::Probed => FailedStatement::Returned,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        connection_origin::{ConnectionOrigin, FailedStatement},
        fake_database_error::FakeDatabaseError,
    };
    use andromeda_postgresql_seaquery::statement_planning::StatementPlanning;
    use pretty_assertions::assert_eq;
    use std::io::{Error as IoError, ErrorKind};

    const UNPROBED: [ConnectionOrigin; 2] = [ConnectionOrigin::PlannedSession, ConnectionOrigin::IdlePool];

    fn lost_connections() -> [sqlx::Error; 7] {
        [
            sqlx::Error::Io(IoError::from(ErrorKind::ConnectionReset)),
            sqlx::Error::Io(IoError::from(ErrorKind::BrokenPipe)),
            sqlx::Error::Io(IoError::from(ErrorKind::UnexpectedEof)),
            FakeDatabaseError::new("terminating connection due to administrator command", "57P01").into_sqlx(),
            FakeDatabaseError::new("the database system is shutting down", "57P03").into_sqlx(),
            FakeDatabaseError::new("terminating connection due to idle-session timeout", "57P05").into_sqlx(),
            FakeDatabaseError::new("connection failure", "08006").into_sqlx(),
        ]
    }

    fn other_failures() -> [sqlx::Error; 9] {
        [
            sqlx::Error::Protocol("unexpected message".to_owned()),
            FakeDatabaseError::new("protocol violation", "08P01").into_sqlx(),
            sqlx::Error::PoolClosed,
            FakeDatabaseError::new("canceling statement due to statement timeout", "57014").into_sqlx(),
            FakeDatabaseError::new("duplicate key value", "23505").into_sqlx(),
            FakeDatabaseError::new("relation does not exist", "42P01").into_sqlx(),
            FakeDatabaseError::new("invalid regular expression", "2201B").into_sqlx(),
            FakeDatabaseError::new("query_wait_timeout", "08P01").into_sqlx(),
            sqlx::Error::RowNotFound,
        ]
    }

    #[test]
    fn a_statement_on_a_connection_taken_without_the_probe_runs_again_when_the_connection_was_lost() {
        for origin in UNPROBED {
            for error in lost_connections() {
                assert_eq!(origin.after_failure(&error), FailedStatement::RunsAgain, "{origin:?}: {error}");
            }
        }
    }

    #[test]
    fn a_failure_other_than_a_lost_connection_is_returned_as_it_is() {
        for origin in UNPROBED {
            for error in other_failures() {
                assert_eq!(origin.after_failure(&error), FailedStatement::Returned, "{origin:?}: {error}");
            }
        }
    }

    #[test]
    fn a_statement_on_a_probed_connection_never_runs_again() {
        for error in lost_connections().into_iter().chain(other_failures()) {
            assert_eq!(ConnectionOrigin::Probed.after_failure(&error), FailedStatement::Returned, "{error}");
        }
    }

    #[test]
    fn only_a_connection_of_the_pool_sets_the_planning_in_a_transaction() {
        let planning = StatementPlanning::GenericGatedBranches;
        assert_eq!(ConnectionOrigin::PlannedSession.transaction(planning), None);
        assert_eq!(ConnectionOrigin::IdlePool.transaction(planning), planning.transaction());
        assert_eq!(ConnectionOrigin::Probed.transaction(planning), planning.transaction());
        assert!(planning.transaction().is_some());
    }

    #[test]
    fn a_planning_that_sets_nothing_runs_in_no_transaction_anywhere() {
        for origin in [ConnectionOrigin::PlannedSession, ConnectionOrigin::IdlePool, ConnectionOrigin::Probed] {
            assert_eq!(origin.transaction(StatementPlanning::Cached), None, "{origin:?}");
        }
    }
}
