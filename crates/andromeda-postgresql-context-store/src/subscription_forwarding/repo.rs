//! The repository of the subscription forwarding mappings and of what they owe.

use crate::store_fault::persistence_error;
use andromeda_postgresql_pool::idle_checkout::begin_idle;
use andromeda_postgresql_seaquery::{statement::Statement, transaction::TransactionStart};
use andromeda_subscription_forwarding::error::SubscriptionForwardingError;
use sqlx::{PgConnection, Postgres, Transaction, postgres::PgPool};

/// Repository over `subscription_companions`, `forwarded_subscriptions` and the
/// tables of what either still owes.
#[derive(Debug)]
pub struct SubscriptionForwardingRepository {
    /// The tenant connection pool.
    pool: PgPool,
}

impl SubscriptionForwardingRepository {
    /// Create a repository backed by the given tenant pool.
    #[must_use]
    pub fn new(pool: &PgPool) -> SubscriptionForwardingRepository {
        SubscriptionForwardingRepository { pool: pool.clone() }
    }

    /// Borrow the pool for the store implementation.
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Begin a transaction of several statements.
    pub(super) async fn begin(&self) -> Result<Transaction<'static, Postgres>, SubscriptionForwardingError> {
        begin_idle(&self.pool, &TransactionStart::default())
            .await
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))
    }

    /// Execute `statement` on its own, answering how many rows it wrote.
    pub(super) async fn run(&self, statement: &impl Statement) -> Result<u64, SubscriptionForwardingError> {
        statement
            .to_query()
            .execute(&self.pool)
            .await
            .map(|executed| executed.rows_affected())
            .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))
    }
}

/// Execute `statement` in the transaction open on `connection`, answering how
/// many rows it wrote.
pub(super) async fn execute(connection: &mut PgConnection, statement: &impl Statement) -> Result<u64, SubscriptionForwardingError> {
    statement
        .to_query()
        .execute(connection)
        .await
        .map(|executed| executed.rows_affected())
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))
}

/// Commit `transaction`.
pub(super) async fn committed(transaction: Transaction<'static, Postgres>) -> Result<(), SubscriptionForwardingError> {
    transaction
        .commit()
        .await
        .map_err(|error| persistence_error::<SubscriptionForwardingError>(error))
}
