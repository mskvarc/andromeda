//! A read of several statements over one snapshot of the database, its last
//! statement's rows handed over as the server sends them.
//!
//! The read begins its transaction `READ ONLY` at the isolation level it asks
//! for, with the settings of its statements' planning, in one command, and
//! every statement of it runs on its one connection, so under `REPEATABLE
//! READ` each reads the snapshot the first one took. The last statement's
//! rows are handed over one at a time and the transaction is committed once
//! its last row has been read; a read that streams no last statement is ended
//! by its holder, which commits it. Either way the connection goes back to
//! its pool. A read let go of before its end closes its connection, which
//! ends the transaction on the server, instead of returning it to its pool,
//! so the server stops sending the rest of the result and no later holder
//! inherits the transaction.

use crate::{acquire_deadline::AcquireDeadline, open_read::OpenRead, pool_share::PoolShare, row_stream::RowStream};
use andromeda_postgresql_seaquery::{
    statement::Statement,
    statement_planning::StatementPlanning,
    transaction::{Isolation, TransactionAccess, TransactionStart, commit_opened},
};
use async_stream::try_stream;
use futures::TryStreamExt;
use sqlx::{Postgres, pool::PoolConnection, postgres::PgRow};
use tokio::{sync::OwnedSemaphorePermit, time::timeout};

/// A read of several statements over one snapshot, holding its connection and
/// the read share's permit until it ends.
#[derive(Debug)]
pub struct SnapshotRead {
    /// The connection the transaction runs on, closed unless the read ended.
    read: OpenRead,
    /// The read share's permit, released once the connection is let go of.
    permit: OwnedSemaphorePermit,
}

impl PoolShare {
    /// A `READ ONLY` read over one snapshot taken at `isolation`, its
    /// statements planned `planning`, once the share admits a holder, on an
    /// idle connection of the pool when one is, and begun once more on a
    /// probed connection when the `BEGIN` finds the idle one lost. The whole
    /// begin is bounded by the pool's acquire deadline, as
    /// [`PoolShare::begin`] is.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::PoolTimedOut`] when no permit and connection are
    /// free, or the `BEGIN` is not answered, within the acquire deadline, the
    /// pool's error when a connection cannot be opened, and the driver's error
    /// when the transaction cannot begin.
    pub async fn begin_snapshot(&self, isolation: Isolation, planning: StatementPlanning) -> Result<SnapshotRead, sqlx::Error> {
        let start = &planning.transaction_at(isolation).with_access(TransactionAccess::ReadOnly);
        let deadline = AcquireDeadline::starting_now(self.acquire_timeout);
        let begun = timeout(deadline.left(), self.exchange_admitted(deadline, move |connection| opened(connection, start)))
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut));
        let (read, permit) = begun?;
        Ok(SnapshotRead { read, permit })
    }
}

/// The read `start` begins on `connection`, which a failed `BEGIN` closes.
///
/// # Errors
///
/// Returns the driver's error when the transaction cannot begin.
async fn opened(connection: PoolConnection<Postgres>, start: &TransactionStart) -> Result<OpenRead, sqlx::Error> {
    let mut read = OpenRead::new(connection);
    start.open_on(read.connection()).await?;
    Ok(read)
}

impl SnapshotRead {
    /// Run `statement`, which only reads, in the snapshot.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the statement fails, after which the
    /// transaction runs no other statement.
    pub async fn fetch<S: Statement>(&mut self, statement: &S) -> Result<Vec<PgRow>, sqlx::Error> {
        statement.to_query().fetch_all(self.read.connection()).await
    }

    /// End the read without a last statement streamed: commit the
    /// transaction, which returns the connection to its pool.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the commit fails, after which the
    /// connection is closed rather than returned.
    pub async fn end(mut self) -> Result<(), sqlx::Error> {
        commit_opened(self.read.connection()).await?;
        self.read.ended();
        Ok(())
    }

    /// Run `statement`, which only reads, as the snapshot's last, handing its
    /// rows over as the server sends them, and commit once the last has been
    /// read, which returns the connection to its pool.
    ///
    /// The stream yields the driver's error when the statement or the commit
    /// fails, and then ends.
    pub fn stream<S: Statement + 'static>(self, statement: S) -> RowStream {
        let SnapshotRead { read, permit } = self;
        Box::pin(try_stream! {
            let _admitted = permit;
            let mut read = read;
            {
                let mut rows = statement.to_query().fetch(read.connection());
                while let Some(row) = rows.try_next().await? {
                    yield row;
                }
            }
            commit_opened(read.connection()).await?;
            read.ended();
        })
    }
}
