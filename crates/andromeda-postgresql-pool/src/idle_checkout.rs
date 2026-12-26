//! A request's checkout of a pool: an idle connection taken without the probe
//! an acquire runs, its first exchange the probe.
//!
//! A connection the pool holds idle was readied, and pinged by the driver,
//! when its last holder handed it back. Taking it without the acquire's probe
//! leaves the driver's release ping the one liveness round trip a checkout
//! makes beside its statements. Only when the pool has none idle, or other
//! holders already wait for one, does a checkout wait for a connection the
//! pool probes or opens. Where the connection came from decides what a failure
//! of its first exchange means: a read runs once more, and a transaction begins
//! once more, on a probed connection when that exchange finds the idle one
//! lost.
//!
//! A write sent outside a transaction keeps the probe: its outcome is unknown
//! once its connection is lost, so it cannot be sent again.

use crate::{connection_opening::acquire_or_open, connection_origin::ConnectionOrigin, rerun::Rerun};
use andromeda_postgresql_seaquery::transaction::TransactionStart;
use sqlx::{PgPool, Postgres, Transaction, pool::PoolConnection};
use std::future::Future;

/// A connection of `pool` and where it came from: an idle one taken without
/// the probe an acquire runs, else one the pool probes or opens.
///
/// # Errors
///
/// Returns the pool's error when no connection is handed out within its
/// acquire deadline or one cannot be opened.
pub(crate) async fn idle_or_probed(pool: &PgPool) -> Result<(PoolConnection<Postgres>, ConnectionOrigin), sqlx::Error> {
    match pool.try_acquire() {
        Some(idle) => Ok((idle, ConnectionOrigin::IdlePool)),
        None => Ok((acquire_or_open(pool).await?, ConnectionOrigin::Probed)),
    }
}

/// Run `exchange` on a connection of `pool` taken idle when one is, and once
/// more on a probed connection when its failure says the idle one was lost.
///
/// The second connection is waited for within what is left of the pool's
/// acquire deadline counted from this call.
///
/// # Errors
///
/// Returns the pool's error when no connection is handed out within its
/// acquire deadline, and the exchange's error otherwise.
async fn run_idle<T, Exchange, Answer>(pool: &PgPool, mut exchange: Exchange) -> Result<T, sqlx::Error>
where
    Exchange: FnMut(PoolConnection<Postgres>) -> Answer,
    Answer: Future<Output = Result<T, sqlx::Error>>,
{
    let rerun = Rerun::of_pool(pool);
    let (connection, origin) = idle_or_probed(pool).await?;
    rerun.run(connection, origin, |connection, _origin| exchange(connection)).await
}

/// Run `read`, which only reads, on a connection of `pool` taken idle when
/// one is, and once more on a probed connection when the idle one was lost.
///
/// `read` owns the connection it is handed and returns the future that reads
/// on it, so the read borrows nothing but what it captures. It may run
/// several statements, a read transaction among them, and runs again as a
/// whole. The second connection is waited for within what is left of the
/// pool's acquire deadline counted from this call.
///
/// # Errors
///
/// Returns the pool's error when no connection is handed out within its
/// acquire deadline, and `read`'s error otherwise. A failure that says the idle
/// connection itself ended runs `read` again on a probed connection, and the
/// error of that run is returned. When no probed connection is handed out in
/// time, the lost connection's error is.
pub async fn read_idle<T, Read, Answer>(pool: &PgPool, read: Read) -> Result<T, sqlx::Error>
where
    Read: FnMut(PoolConnection<Postgres>) -> Answer,
    Answer: Future<Output = Result<T, sqlx::Error>>,
{
    run_idle(pool, read).await
}

/// Begin a transaction as `start` sets out on a connection of `pool` taken
/// idle when one is, and once more on a probed connection when the `BEGIN`
/// finds the idle one lost.
///
/// Nothing has run on the server before the `BEGIN`, so beginning again is
/// sound for a transaction that writes. A failure once the transaction has
/// begun is its holder's.
///
/// # Errors
///
/// Returns the pool's error when no connection is handed out within its
/// acquire deadline, and the driver's error when the transaction cannot
/// begin. A failure that says the idle connection itself ended begins again on
/// a probed connection, and the error of that attempt is returned. When no
/// probed connection is handed out in time, the lost connection's error is.
pub async fn begin_idle(pool: &PgPool, start: &TransactionStart) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
    run_idle(pool, move |connection| start.begin_holding(connection)).await
}

#[cfg(test)]
mod tests {
    use crate::{
        idle_checkout::{begin_idle, read_idle},
        pool_options::configure_pool_options,
    };
    use andromeda_postgresql_seaquery::{literal::int_literal, statement::Statement, transaction::TransactionStart};
    use sea_query::Query;
    use std::{future::Future, time::Duration};

    fn lazy_pool() -> sqlx::PgPool {
        configure_pool_options(1, Duration::from_millis(50))
            .connect_lazy("postgres://unreachable.invalid/none")
            .expect("a lazy pool")
    }

    /// Store ports return `Send` futures, so a read borrowing its statement,
    /// and a begin borrowing its start, must stay `Send`.
    fn sendable<F: Future + Send>(future: F) -> F {
        future
    }

    #[tokio::test]
    async fn a_read_or_a_begin_borrowing_what_it_sends_is_send() {
        let pool = lazy_pool();
        let statement = &Query::select().expr(int_literal(1)).to_owned();
        let read = sendable(read_idle(&pool, |mut connection| async move {
            statement.to_query().fetch_all(&mut *connection).await
        }));
        assert!(read.await.is_err(), "an unreachable pool hands out no connection");
        let start = TransactionStart::default();
        let begun = sendable(begin_idle(&pool, &start));
        assert!(begun.await.is_err(), "an unreachable pool hands out no connection");
    }
}
