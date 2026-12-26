//! Running an exchange once more on a probed connection when the connection
//! it took without the probe turns out lost.
//!
//! A connection lost while it sat idle, because its server restarted or ended
//! the session, fails the first exchange sent on it. An exchange on a
//! connection taken without the probe an acquire runs, whose failure says the
//! connection itself ended, runs once more on a connection the pool probes or
//! opens as it hands it out. A read only reads, so running it again is sound
//! whether the connection was lost before it or while it ran, and a read of
//! several statements, a read transaction among them, runs again as a whole. A
//! `BEGIN` that fails leaves nothing on the server, so beginning again is sound
//! for any transaction. The lost connection goes back to its pool, whose
//! release hook or ping finds it ended and closes it.
//!
//! The connection is waited for within what is left of the holder's acquire
//! deadline, and an exchange that gets none in time returns the failure of its
//! lost connection. A failure on a probed connection, and every failure that
//! is not the loss of the connection, is returned as it is.

use crate::{
    acquire_deadline::AcquireDeadline,
    connection_opening::acquire_or_open,
    connection_origin::{ConnectionOrigin, FailedStatement},
};
use sqlx::{PgPool, Postgres, pool::PoolConnection};
use std::future::Future;
use tokio::time::timeout;

/// Where an exchange whose connection was lost runs again: a connection of
/// `pool`, which probes or opens it as it hands it out.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Rerun<'pool> {
    /// The pool the probed connection comes from.
    pool: &'pool PgPool,
    /// The holder's acquire deadline, within what is left of which it waits
    /// for a connection of `pool`.
    deadline: AcquireDeadline,
}

impl Rerun<'_> {
    /// An exchange run again on a connection of `pool`, waited for within
    /// what is left of `deadline`.
    pub(crate) const fn new(pool: &PgPool, deadline: AcquireDeadline) -> Rerun<'_> {
        Rerun { pool, deadline }
    }

    /// An exchange run again on a connection of `pool`, waited for within what
    /// is left of the pool's own acquire deadline counted from now.
    pub(crate) fn of_pool(pool: &PgPool) -> Rerun<'_> {
        Rerun::new(pool, AcquireDeadline::starting_now(pool.options().get_acquire_timeout()))
    }

    /// Run `exchange` on `connection`, which came from `origin`, and once more
    /// on a probed connection of the pool when its failure says `connection`
    /// was lost.
    ///
    /// The exchange owns the connection it is handed, so the future it
    /// returns borrows nothing of the exchange itself and stays `Send`
    /// wherever what it captures is.
    ///
    /// # Errors
    ///
    /// Returns the exchange's error. An exchange whose connection, taken
    /// without the probe, was lost returns the error of its run on a probed
    /// connection, or the error of its lost connection when no probed one was
    /// handed out within the acquire deadline.
    pub(crate) async fn run<T, Exchange, Answer>(
        self,
        connection: PoolConnection<Postgres>,
        origin: ConnectionOrigin,
        mut exchange: Exchange,
    ) -> Result<T, sqlx::Error>
    where
        Exchange: FnMut(PoolConnection<Postgres>, ConnectionOrigin) -> Answer,
        Answer: Future<Output = Result<T, sqlx::Error>>,
    {
        let failure = match exchange(connection, origin).await {
            Ok(answer) => return Ok(answer),
            Err(failure) => failure,
        };
        match origin.after_failure(&failure) {
            FailedStatement::Returned => Err(failure),
            FailedStatement::RunsAgain => {
                tracing::debug!(error = %failure, ?origin, "a connection taken without the acquire probe was lost; its exchange runs again on a probed one");
                match self.probed().await {
                    Ok(probed) => exchange(probed, ConnectionOrigin::Probed).await,
                    Err(error) => {
                        tracing::debug!(%error, "no probed connection could be taken in place of a lost one, so its exchange returns the lost connection's failure");
                        Err(failure)
                    }
                }
            }
        }
    }

    /// A connection of the pool, which probes or opens it as it hands it out.
    ///
    /// # Errors
    ///
    /// Returns [`sqlx::Error::PoolTimedOut`] when no connection is handed out
    /// within what is left of the acquire deadline, and the pool's error when
    /// one cannot be opened.
    pub(crate) async fn probed(self) -> Result<PoolConnection<Postgres>, sqlx::Error> {
        timeout(self.deadline.left(), acquire_or_open(self.pool))
            .await
            .unwrap_or(Err(sqlx::Error::PoolTimedOut))
    }
}
