//! A transaction begun only where a pool can lend a connection at once, for a
//! holder that still waits for another connection of the same pool.
//!
//! A write computed from an Entity's current state reads it on one connection
//! while its transaction may begin on another, so the request holds the
//! transaction's connection while its read may still wait for one. The
//! transaction therefore begins only on a connection the pool holds idle,
//! never waiting for one, and only while fewer than half the pool's
//! connections hold a transaction begun this way. At least as many
//! connections then serve the reads, and every other holder of a connection
//! ends without waiting for a read: no request waits for a connection that
//! only a request waiting for it would hand back. When the transaction cannot
//! begin at once, none begins.
//!
//! It also begins only while another connection stays idle beside the one it
//! takes. The request reads more than its state on the way to its writes, the
//! name dictionaries' schema check among them, and a connection still
//! answering the ping that hands it back is not idle. Without one to spare,
//! such a read opens a connection, three exchanges more than the one the
//! early `BEGIN` saves.

use andromeda_postgresql_seaquery::transaction::TransactionStart;
use sqlx::{PgPool, Postgres, Transaction};
use tokio::sync::{Semaphore, SemaphorePermit};

/// How many idle connections a transaction begun this way leaves to the
/// other reads of its request.
const SPARED_IDLE: usize = 1;

/// The transactions of one pool that may be begun beside a wait for another
/// of its connections.
#[derive(Debug)]
pub struct IdleBegins {
    /// The pool the transactions are begun on.
    pool: PgPool,
    /// One permit per transaction that may be begun this way.
    permits: Semaphore,
}

/// A transaction an [`IdleBegins`] began, holding its permit until it is
/// handed over.
#[derive(Debug)]
pub struct IdleBegun<'a> {
    /// The transaction, declared first so its connection goes back to the
    /// pool before the permit admits another.
    transaction: Transaction<'static, Postgres>,
    /// The permit it was begun under.
    _permit: SemaphorePermit<'a>,
}

impl IdleBegins {
    /// The transactions of `pool` that may be begun this way: fewer than half
    /// its connections, none for a pool of fewer than three.
    #[must_use]
    pub fn of_pool(pool: &PgPool) -> IdleBegins {
        let connections = pool.options().get_max_connections().saturating_sub(1) / 2;
        IdleBegins {
            pool: pool.clone(),
            permits: Semaphore::new(usize::try_from(connections).map_or(Semaphore::MAX_PERMITS, |count| count.min(Semaphore::MAX_PERMITS))),
        }
    }

    /// Begin a transaction as `start` sets out on a connection the pool holds
    /// idle, while a permit is free and another connection stays idle beside
    /// it; `None` when one of them is not at hand or the transaction does not
    /// begin.
    pub async fn begin(&self, start: &TransactionStart) -> Option<IdleBegun<'_>> {
        if self.pool.num_idle() < SPARED_IDLE + 1 {
            return None;
        }
        let permit = self.permits.try_acquire().ok()?;
        let connection = self.pool.try_acquire()?;
        match start.begin_holding(connection).await {
            Ok(transaction) => Some(IdleBegun { transaction, _permit: permit }),
            Err(error) => {
                tracing::debug!(%error, "a transaction did not begin on an idle connection; its holder begins one when it needs it");
                None
            }
        }
    }
}

impl IdleBegun<'_> {
    /// The transaction, its permit given back: its holder waits for no other
    /// connection now.
    #[must_use]
    pub fn into_transaction(self) -> Transaction<'static, Postgres> {
        self.transaction
    }
}

#[cfg(test)]
mod tests {
    use crate::{idle_begin::IdleBegins, pool_options::configure_pool_options};
    use andromeda_postgresql_seaquery::transaction::TransactionStart;
    use pretty_assertions::assert_eq;
    use std::time::Duration;

    fn lazy_pool(connections: u32) -> sqlx::PgPool {
        configure_pool_options(connections, Duration::from_millis(50))
            .connect_lazy("postgres://unreachable.invalid/none")
            .expect("a lazy pool")
    }

    /// Fewer than half the connections may wait for another beside a begun
    /// transaction, so the reads keep at least as many.
    #[tokio::test]
    async fn fewer_than_half_the_pool_may_be_begun_beside_a_wait() {
        for (connections, permits) in [(1, 0), (2, 0), (3, 1), (4, 1), (5, 2), (32, 15)] {
            assert_eq!(
                IdleBegins::of_pool(&lazy_pool(connections)).permits.available_permits(),
                permits,
                "{connections}"
            );
        }
    }

    /// A pool holding no idle connection begins nothing, and waits for none.
    #[tokio::test]
    async fn a_pool_without_an_idle_connection_begins_nothing() {
        let begins = IdleBegins::of_pool(&lazy_pool(8));
        assert!(begins.begin(&TransactionStart::default()).await.is_none());
        assert_eq!(begins.permits.available_permits(), 3, "the permit is given back");
    }
}
