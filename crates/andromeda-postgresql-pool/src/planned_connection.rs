//! A connection a read share admitted for one statement of a planning, or
//! lent it on the whole pool's lane, and how the statement runs on it.
//!
//! The share takes an idle connection without the probe an acquire runs, so a
//! statement that finds one idle sends nothing before its own exchange. On a
//! planned session the planning's settings are the session's own. On a
//! connection of the pool a statement whose planning sets anything sets it in
//! a transaction of its own, whose opening the driver sends and waits on
//! before the statement. The statement only reads, so that transaction ends in
//! the rollback its drop queues on the connection. The pool sends the rollback
//! as it readies the returned connection, so the caller waits for no `COMMIT`,
//! and a transaction that only read ends the same either way.
//!
//! A statement on a connection taken without the probe whose failure says the
//! connection itself ended runs once more, keeping its permit, on a connection
//! of the share's pool that the pool probes as it hands it out, waited for
//! within what is left of the share's acquire deadline counted from the
//! statement's admission.

use crate::{acquire_deadline::AcquireDeadline, connection_origin::ConnectionOrigin, rerun::Rerun};
use andromeda_postgresql_seaquery::{statement::Statement, statement_planning::StatementPlanning, transaction::TransactionStart};
use sqlx::{PgConnection, PgPool, Postgres, pool::PoolConnection, postgres::PgRow};
use tokio::sync::OwnedSemaphorePermit;

/// A connection for one statement, with where it came from and the planning
/// the statement runs as.
#[derive(Debug)]
pub struct PlannedConnection {
    /// The connection.
    pub(crate) connection: PoolConnection<Postgres>,
    /// Where the connection came from, which decides how the planning is put
    /// in force and whether the statement runs again when it fails.
    pub(crate) origin: ConnectionOrigin,
    /// The read share's permit, released once the connection has been
    /// returned; `None` on the whole pool's lane, which no share admits.
    pub(crate) permit: Option<OwnedSemaphorePermit>,
    /// How PostgreSQL plans and runs the statement.
    pub(crate) planning: StatementPlanning,
    /// The share's pool, where the statement runs again when its connection
    /// was lost.
    pub(crate) pool: PgPool,
    /// The statement's acquire deadline, counted from its admission, within
    /// what is left of which it waits for a connection of `pool`.
    pub(crate) deadline: AcquireDeadline,
}

impl PlannedConnection {
    /// The statement planned `planning` on `connection`, which came from
    /// `origin` under `permit`, run again on a connection of `pool` waited for
    /// within what is left of `deadline` when the connection was lost.
    pub(crate) fn new(
        connection: PoolConnection<Postgres>,
        origin: ConnectionOrigin,
        permit: Option<OwnedSemaphorePermit>,
        planning: StatementPlanning,
        pool: &PgPool,
        deadline: AcquireDeadline,
    ) -> PlannedConnection {
        PlannedConnection {
            connection,
            origin,
            permit,
            planning,
            pool: pool.clone(),
            deadline,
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
    pub async fn fetch<S: Statement>(self, statement: &S) -> Result<Vec<PgRow>, sqlx::Error> {
        let PlannedConnection {
            connection,
            origin,
            permit,
            planning,
            pool,
            deadline,
        } = self;
        let rows = Rerun::new(&pool, deadline)
            .run(connection, origin, |mut connection, origin| async move {
                fetch_on(&mut connection, origin.transaction(planning), statement).await
            })
            .await;
        drop(permit);
        rows
    }
}

/// Run `statement` on `connection`, in the transaction `start` opens when
/// there is one.
///
/// # Errors
///
/// Returns the driver's error when the statement fails or the transaction
/// cannot begin.
async fn fetch_on<S: Statement>(connection: &mut PgConnection, start: Option<TransactionStart>, statement: &S) -> Result<Vec<PgRow>, sqlx::Error> {
    let query = statement.to_query();
    let Some(start) = start else {
        return query.fetch_all(connection).await;
    };
    let mut transaction = start.begin_on(connection).await?;
    query.fetch_all(&mut *transaction).await
}
