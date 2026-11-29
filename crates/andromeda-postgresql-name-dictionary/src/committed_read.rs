//! The reads of a dictionary that see a committed snapshot, on an idle
//! connection of its tenant pool.
//!
//! What such a read resolves may be published to the cache, so it runs on a
//! connection of the pool, never on a caller's transaction. It takes an idle
//! connection without the probe an acquire runs, and runs once more on a
//! probed one when the idle connection turns out lost.

use crate::schema_epoch::read_schema_epoch;
use andromeda_postgresql_pool::idle_checkout::read_idle;
use andromeda_postgresql_seaquery::statement::Statement;
use sea_query::SelectStatement;
use sqlx::postgres::{PgPool, PgRow};

/// The rows `statement` reads on a connection of `pool`.
///
/// # Errors
///
/// Returns the driver's error when no connection is handed out or the
/// statement fails.
pub(crate) async fn committed_rows(pool: &PgPool, statement: &SelectStatement) -> Result<Vec<PgRow>, sqlx::Error> {
    read_idle(pool, |mut connection| async move { statement.to_query().fetch_all(&mut *connection).await }).await
}

/// The tenant schema stamp, read on a connection of `pool`.
///
/// # Errors
///
/// Returns the driver's error when no connection is handed out or the read
/// fails.
pub(crate) async fn committed_schema_epoch(pool: &PgPool) -> Result<Option<i64>, sqlx::Error> {
    read_idle(pool, |mut connection| async move { read_schema_epoch(&mut *connection).await }).await
}
