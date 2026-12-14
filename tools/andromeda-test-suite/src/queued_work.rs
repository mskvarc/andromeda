//! The work a tenant database holds queued for its broker's background workers, read over a direct connection to the
//! broker's PostgreSQL server with its administrative login: the history intents a batch answered early queued and the
//! side-effect jobs it queued under live delivery, each with how many of them a worker holds a lease on. No NGSI-LD
//! resource reports either queue.

use andromeda_postgresql_schema::queue::{PendingSideEffects, TemporalAppendIntents};
use andromeda_postgresql_seaquery::statement::Statement;
use sea_query::{Asterisk, Expr, Func, Iden, Query, SelectStatement};
use sqlx::{
    PgPool,
    Row,
    postgres::{PgPoolOptions, PgRow},
};
use std::time::Duration;
use url::Url;

/// The longest a reading waits for its one connection.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);

/// How many rows one queue holds, and how many of them are leased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueDepth {
    /// The rows queued, leased or not.
    pub queued: i64,
    /// The rows a worker holds a lease on, lapsed or live.
    pub leased: i64,
}

/// A direct connection to one tenant database.
#[derive(Debug, Clone)]
pub struct QueuedWork {
    /// One connection, opened on first use.
    pool: PgPool,
}

impl QueuedWork {
    /// The tenant database `database` names, reached over one connection opened on first use.
    ///
    /// # Errors
    ///
    /// Returns the connection error when `database` is not a usable connection string.
    pub fn at(database: &Url) -> Result<QueuedWork, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_lazy(database.as_str())?;
        Ok(QueuedWork { pool })
    }

    /// The history intents queued.
    ///
    /// # Errors
    ///
    /// Returns the database error when the queue cannot be read.
    pub async fn history_intents(&self) -> Result<QueueDepth, sqlx::Error> {
        self.depth(depth_statement(TemporalAppendIntents::Table, TemporalAppendIntents::LeaseUntil))
            .await
    }

    /// The side-effect jobs queued, retired ones included.
    ///
    /// # Errors
    ///
    /// Returns the database error when the queue cannot be read.
    pub async fn side_effect_jobs(&self) -> Result<QueueDepth, sqlx::Error> {
        self.depth(depth_statement(PendingSideEffects::Table, PendingSideEffects::LeaseUntil)).await
    }

    /// The depth `statement` reads.
    async fn depth(&self, statement: SelectStatement) -> Result<QueueDepth, sqlx::Error> {
        let row = statement.to_query().fetch_one(&self.pool).await?;
        queue_depth(&row)
    }
}

/// `SELECT count(*), count(<lease>) FROM <queue>`.
fn depth_statement(queue: impl Iden + 'static, lease: impl Iden + 'static) -> SelectStatement {
    Query::select()
        .expr(Func::count(Expr::col(Asterisk)))
        .expr(Func::count(Expr::col(lease)))
        .from(queue)
        .to_owned()
}

/// One row of [`depth_statement`], decoded.
fn queue_depth(row: &PgRow) -> Result<QueueDepth, sqlx::Error> {
    Ok(QueueDepth {
        queued: row.try_get(0)?,
        leased: row.try_get(1)?,
    })
}

#[cfg(test)]
mod tests {
    use crate::queued_work::depth_statement;
    use andromeda_postgresql_schema::queue::{PendingSideEffects, TemporalAppendIntents};
    use googletest::prelude::*;
    use sea_query::PostgresQueryBuilder;

    #[gtest]
    fn a_depth_counts_the_queued_rows_and_the_leased_ones() {
        expect_that!(
            depth_statement(TemporalAppendIntents::Table, TemporalAppendIntents::LeaseUntil).to_string(PostgresQueryBuilder),
            eq("SELECT COUNT(*), COUNT(\"lease_until\") FROM \"temporal_append_intents\"")
        );
        expect_that!(
            depth_statement(PendingSideEffects::Table, PendingSideEffects::LeaseUntil).to_string(PostgresQueryBuilder),
            eq("SELECT COUNT(*), COUNT(\"lease_until\") FROM \"pending_side_effects\"")
        );
    }
}
