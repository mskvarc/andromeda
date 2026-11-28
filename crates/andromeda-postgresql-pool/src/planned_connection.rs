//! A connection a read share admitted for one statement of a planning, and
//! where that planning's settings come from.
//!
//! On a planned session the settings are the session's own. On a connection
//! of the pool the statement sets them in a transaction of its own, whose
//! opening the driver sends and waits on before the statement. The statement
//! only reads, so that transaction ends in the rollback its drop queues on the
//! connection. The pool sends the rollback with the readiness probe it runs on
//! the returned connection, so the caller waits for no `COMMIT`, and a
//! transaction that only read ends the same either way.

use crate::pool_share::SharedConnection;
use andromeda_postgresql_seaquery::{statement::Statement, statement_planning::StatementPlanning, transaction::TransactionStart};
use sea_query::SelectStatement;
use sqlx::postgres::PgRow;

/// A connection for one statement, with the transaction that sets its
/// planning when the connection's session does not.
#[derive(Debug)]
pub struct PlannedConnection {
    /// The connection, with the share's permit.
    connection: SharedConnection,
    /// The transaction the statement runs in; `None` when the session already
    /// plans as the statement asks or the planning sets nothing.
    start: Option<TransactionStart>,
}

impl PlannedConnection {
    /// A planned session, opened with the statement's planning in force.
    pub(crate) const fn settled(connection: SharedConnection) -> PlannedConnection {
        PlannedConnection { connection, start: None }
    }

    /// A connection of the pool, on which a statement planned `planning` sets
    /// that planning in a transaction of its own.
    pub(crate) fn planning(connection: SharedConnection, planning: StatementPlanning) -> PlannedConnection {
        PlannedConnection {
            connection,
            start: planning.transaction(),
        }
    }

    /// Run `statement`, which only reads, then hand the connection back.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the statement fails or its transaction
    /// cannot begin.
    pub async fn fetch(self, statement: &SelectStatement) -> Result<Vec<PgRow>, sqlx::Error> {
        let PlannedConnection { mut connection, start } = self;
        let query = statement.to_query();
        let Some(start) = start else {
            return query.fetch_all(&mut **connection).await;
        };
        let mut transaction = start.begin_on(&mut connection).await?;
        query.fetch_all(&mut *transaction).await
    }
}
