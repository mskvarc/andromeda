//! The statements a tenant database ran, as `pg_stat_statements` counts them, read over a direct connection to the
//! PostgreSQL server of the broker holding the tenant, with the server's administrative login. The extension is
//! preloaded by the server image and creates its view in a database once asked to, which a test does for the private
//! tenant it reads.

use crate::{
    config::{BrokerRole, SuiteConfig},
    config_error::ConfigError,
    database_name::DatabaseName,
};
use andromeda_postgresql_seaquery::{command::Command, extension_creation::ExtensionCreation, introspection::current_database_oid, statement::Statement};
use sea_query::{Alias, Expr, ExprTrait, Iden, Query};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use std::{collections::BTreeMap, time::Duration};

/// The longest a reading waits for its one connection.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);

/// The extension that counts the statements.
const EXTENSION: &str = "pg_stat_statements";

/// `pg_stat_statements`: one row per statement shape a role ran in a database.
#[derive(Iden, Clone, Copy)]
enum PgStatStatements {
    /// The view itself.
    #[iden = "pg_stat_statements"]
    Table,
    /// The object identifier of the database the statement ran in.
    Dbid,
    /// The hash of the statement's normalised shape, equal for two statements that differ only in their bound values.
    Queryid,
    /// The text of the first statement of the shape, its values replaced by parameter markers.
    Query,
    /// How many times the statement ran.
    Calls,
}

/// The hash `pg_stat_statements` gives a statement's normalised shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, derive_more::Display)]
pub struct QueryId(i64);

/// How many times each statement shape ran, by the shape.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatementCalls(BTreeMap<QueryId, u64>);

impl StatementCalls {
    /// The number of times every counted shape ran, together.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.0.values().sum()
    }

    /// The counted shapes, in the order of their hash.
    #[must_use]
    pub fn shapes(&self) -> Vec<QueryId> {
        self.0.keys().copied().collect()
    }

    /// How many times each counted shape ran, in the order of the hash.
    #[must_use]
    pub fn counts(&self) -> Vec<u64> {
        self.0.values().copied().collect()
    }
}

/// Why the statistics of a database could not be read.
#[derive(Debug, thiserror::Error)]
pub enum StatementStatisticsError {
    /// The stack names no server for the broker.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The server could not be reached or the statement failed.
    #[error("the tenant database could not be read")]
    Server(#[from] sqlx::Error),
    /// A count the server answered is below zero.
    #[error("the server counted {0} calls")]
    NegativeCount(i64),
}

/// A direct connection to one tenant database on the server of one broker.
#[derive(Debug, Clone)]
pub struct StatementStatistics {
    /// One connection, opened on first use.
    pool: PgPool,
}

impl StatementStatistics {
    /// The tenant database `database` on the server of the broker of `role`.
    ///
    /// # Errors
    ///
    /// Returns [`StatementStatisticsError::Config`] when the stack names no such server.
    pub fn of(role: BrokerRole, database: &DatabaseName) -> Result<StatementStatistics, StatementStatisticsError> {
        let config = SuiteConfig::get().map_err(Clone::clone)?;
        let server = config.servers().database(role, database)?;
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_lazy(server.as_str())?;
        Ok(StatementStatistics { pool })
    }

    /// Gives the database the view of `pg_stat_statements`, unless it holds it already. The server counts the
    /// statements of every database whether or not it has the view.
    ///
    /// # Errors
    ///
    /// Returns [`StatementStatisticsError::Server`] when the server cannot be reached or refuses the extension.
    pub async fn enable(&self) -> Result<(), StatementStatisticsError> {
        ExtensionCreation::new(Alias::new(EXTENSION)).to_query().execute(&self.pool).await?;
        Ok(())
    }

    /// How many times each statement shape ran in this database whose text holds `fragment`.
    ///
    /// # Errors
    ///
    /// Returns [`StatementStatisticsError`] when the database cannot be read or holds no view of the statistics.
    pub async fn calls_containing(&self, fragment: &str) -> Result<StatementCalls, StatementStatisticsError> {
        let statement = Query::select()
            .columns([PgStatStatements::Queryid, PgStatStatements::Calls])
            .from(PgStatStatements::Table)
            .and_where(Expr::col(PgStatStatements::Dbid).eq(current_database_oid()))
            .and_where(Expr::col(PgStatStatements::Query).like(containing(fragment)))
            .to_owned();
        let mut calls = BTreeMap::new();
        for row in statement.to_query().fetch_all(&self.pool).await? {
            let query_id = QueryId(row.try_get(PgStatStatements::Queryid.unquoted())?);
            let ran: i64 = row.try_get(PgStatStatements::Calls.unquoted())?;
            let ran = u64::try_from(ran).map_err(|_| StatementStatisticsError::NegativeCount(ran))?;
            *calls.entry(query_id).or_insert(0) += ran;
        }
        Ok(StatementCalls(calls))
    }
}

/// The `LIKE` pattern matching text that holds `fragment` literally, whatever the characters of the fragment.
fn containing(fragment: &str) -> String {
    let escaped = fragment.replace('\\', r"\\").replace('%', r"\%").replace('_', r"\_");
    format!("%{escaped}%")
}

#[cfg(test)]
mod tests {
    use crate::statement_statistics::containing;
    use googletest::prelude::*;

    #[gtest]
    fn an_underscore_of_the_fragment_matches_itself_alone() {
        expect_that!(containing("read_entity_id"), eq(r"%read\_entity\_id%"));
    }

    #[gtest]
    fn a_percent_sign_and_a_backslash_of_the_fragment_are_escaped() {
        expect_that!(containing(r"50%\"), eq(r"%50\%\\%"));
    }
}
