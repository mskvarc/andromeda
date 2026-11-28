//! A connection a read share admitted for one statement of a planning, and
//! how the statement runs on it.
//!
//! The share takes an idle connection without the readiness probe an acquire
//! runs, so a statement that finds one idle sends nothing before its own
//! exchange. On a planned session the planning's settings are the session's
//! own. On a connection of the pool a statement whose planning sets anything
//! sets it in a transaction of its own, whose opening the driver sends and
//! waits on before the statement. The statement only reads, so that transaction ends in the
//! rollback its drop queues on the connection. The pool sends the rollback
//! with the readiness probe it runs on the returned connection, so the caller
//! waits for no `COMMIT`, and a transaction that only read ends the same
//! either way.
//!
//! A connection lost while it sat idle, because its server restarted or ended
//! the session, fails the statement's first exchange. A statement on a
//! connection taken without the probe whose failure says the connection
//! itself ended runs once more, keeping its permit, on a connection the pool
//! probes as it hands it out, and the lost connection is closed rather than
//! handed back. The statement only reads, so running it again is sound
//! whether the connection was lost before it or while it ran. The connection
//! is waited for within what is left of the share's acquire deadline, counted
//! from the statement's admission, and a statement that gets none in time
//! returns the failure of its lost connection. A failure on a probed
//! connection, and every failure that is not the loss of the connection, is
//! returned as it is.

use crate::{
    acquire_deadline::AcquireDeadline,
    connection_origin::{ConnectionOrigin, FailedStatement},
    pool_share::SharedConnection,
};
use andromeda_postgresql_seaquery::{statement::Statement, statement_planning::StatementPlanning, transaction::TransactionStart};
use sea_query::SelectStatement;
use sqlx::{PgPool, postgres::PgRow};
use tokio::time::timeout;

/// A connection for one statement, with where it came from and the planning
/// the statement runs as.
#[derive(Debug)]
pub struct PlannedConnection {
    /// The connection, with the share's permit.
    connection: SharedConnection,
    /// Where the connection came from, which decides whether the statement
    /// sets its planning in a transaction and whether it runs again.
    origin: ConnectionOrigin,
    /// How PostgreSQL plans and runs the statement.
    planning: StatementPlanning,
    /// Where the statement runs again when its connection was lost.
    rerun: Rerun,
}

/// Where a statement whose connection was lost runs again: a connection of
/// the share's pool, which probes it as it hands it out.
#[derive(Debug)]
pub(crate) struct Rerun {
    /// The share's pool.
    pool: PgPool,
    /// The statement's acquire deadline, counted from its admission, within
    /// what is left of which it waits for a connection of `pool`.
    deadline: AcquireDeadline,
}

impl PlannedConnection {
    /// The statement planned `planning` on `connection`, which came from
    /// `origin`, run again as `rerun` says when the connection was lost.
    pub(crate) const fn new(connection: SharedConnection, origin: ConnectionOrigin, planning: StatementPlanning, rerun: Rerun) -> PlannedConnection {
        PlannedConnection {
            connection,
            origin,
            planning,
            rerun,
        }
    }

    /// Run `statement`, which only reads, then hand the connection back.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the statement fails or its transaction
    /// cannot begin. A statement whose connection, taken without the probe,
    /// was lost returns the error of its run on a probed connection, or the
    /// error of its lost connection when no probed one was handed out within
    /// the share's acquire deadline.
    pub async fn fetch(self, statement: &SelectStatement) -> Result<Vec<PgRow>, sqlx::Error> {
        let PlannedConnection {
            mut connection,
            origin,
            planning,
            rerun,
        } = self;
        let failure = match fetch_on(&mut connection, origin.transaction(planning), statement).await {
            Ok(rows) => return Ok(rows),
            Err(failure) => failure,
        };
        match origin.after_failure(&failure) {
            FailedStatement::Returned => Err(failure),
            FailedStatement::RunsAgain => {
                tracing::debug!(error = %failure, ?origin, "a connection taken without the acquire probe was lost; its statement runs again on a probed one");
                match rerun.connection(connection).await {
                    Ok(mut probed) => fetch_on(&mut probed, ConnectionOrigin::Probed.transaction(planning), statement).await,
                    Err(error) => {
                        tracing::debug!(%error, "no probed connection could be taken in place of a lost one, so its statement returns the lost connection's failure");
                        Err(failure)
                    }
                }
            }
        }
    }
}

impl Rerun {
    /// A statement run again on a connection of `pool`, waited for within
    /// what is left of `deadline`.
    pub(crate) const fn new(pool: PgPool, deadline: AcquireDeadline) -> Rerun {
        Rerun { pool, deadline }
    }

    /// The admission of `lost` on a probed connection of the pool, `lost`'s
    /// own connection closed.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::PoolTimedOut`] when no connection is handed out
    /// within what is left of the acquire deadline, and the pool's error when
    /// one cannot be opened.
    async fn connection(&self, lost: SharedConnection) -> Result<SharedConnection, sqlx::Error> {
        timeout(self.deadline.left(), lost.replaced_from(&self.pool))
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut))
    }
}

/// Run `statement` on `connection`, in the transaction `start` opens when
/// there is one.
///
/// # Errors
///
/// Returns the driver's error when the statement fails or the transaction
/// cannot begin.
async fn fetch_on(connection: &mut SharedConnection, start: Option<TransactionStart>, statement: &SelectStatement) -> Result<Vec<PgRow>, sqlx::Error> {
    let query = statement.to_query();
    let Some(start) = start else {
        return query.fetch_all(&mut ***connection).await;
    };
    let mut transaction = start.begin_on(connection).await?;
    query.fetch_all(&mut *transaction).await
}
