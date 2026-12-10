//! The live and dead rows of one table of a tenant database, and the rows written to it, read from
//! `pg_stat_user_tables` over a direct connection to the PostgreSQL server of the broker holding the tenant, with the
//! server's administrative login. An operator reads the same view to see whether a vacuum has caught up with a
//! deletion, or how many rows a load rewrote.

use crate::{
    config::{BrokerRole, SuiteConfig},
    config_error::ConfigError,
    database_name::DatabaseName,
};
use andromeda_postgresql_seaquery::{command::Command, maintenance::vacuum_analyze, statement::Statement, system_catalog::PgStatUserTables};
use derive_more::Display;
use sea_query::{Alias, Expr, ExprTrait, Iden, Query};
use sqlx::{PgPool, Row, postgres::PgPoolOptions};
use std::time::Duration;
use strum::IntoStaticStr;

/// The longest a reading waits for its one connection.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);

/// The schema holding a tenant's live relations.
const LIVE_SCHEMA: &str = "public";

/// A table of a tenant's live branch whose statistics a test reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, IntoStaticStr, strum::Display)]
#[strum(serialize_all = "snake_case")]
pub enum TenantTable {
    /// `current_attributes`, one row per attribute instance.
    CurrentAttributes,
    /// `entities`, the identity row of each Entity.
    Entities,
    /// `entity_type_members`, one row per type of each Entity.
    EntityTypeMembers,
}

/// The rows of a table as the server's statistics estimate them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
#[display("{live} live, {dead} dead")]
pub struct TupleCounts {
    /// `n_live_tup`.
    pub live: u64,
    /// `n_dead_tup`.
    pub dead: u64,
}

impl TupleCounts {
    /// Whether the dead rows make up less than `percent` of all rows. A table without rows has no dead share.
    #[must_use]
    pub const fn dead_share_below(self, percent: u64) -> bool {
        self.dead == 0 || self.dead.saturating_mul(100) < self.live.saturating_add(self.dead).saturating_mul(percent)
    }
}

/// The rows written to a table as the server's statistics count them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Display)]
#[display("{inserted} inserted, {updated} updated ({hot_updated} heap-only)")]
pub struct TupleChanges {
    /// `n_tup_ins`.
    pub inserted: u64,
    /// `n_tup_upd`, heap-only updates included.
    pub updated: u64,
    /// `n_tup_hot_upd`.
    pub hot_updated: u64,
}

/// Why a table's statistics could not be read.
#[derive(Debug, thiserror::Error)]
pub enum TableStatisticsError {
    /// The stack names no server for the broker.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The server could not be reached or the statement failed.
    #[error("the tenant database could not be read")]
    Server(#[from] sqlx::Error),
    /// The database holds no such table.
    #[error("the tenant database holds no table {0}")]
    NoTable(TenantTable),
    /// A count the server answered is below zero.
    #[error("the server counted {0} rows")]
    NegativeCount(i64),
}

/// A direct connection to one tenant database on the server of one broker.
#[derive(Debug, Clone)]
pub struct TableStatistics {
    /// One connection, opened on first use.
    pool: PgPool,
}

impl TableStatistics {
    /// The tenant database `database` on the server of the broker of `role`.
    ///
    /// # Errors
    ///
    /// Returns [`TableStatisticsError::Config`] when the stack names no such server.
    pub fn of(role: BrokerRole, database: &DatabaseName) -> Result<TableStatistics, TableStatisticsError> {
        let config = SuiteConfig::get().map_err(Clone::clone)?;
        let server = config.servers().database(role, database)?;
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_lazy(server.as_str())?;
        Ok(TableStatistics { pool })
    }

    /// The live and dead rows of `table` now.
    ///
    /// # Errors
    ///
    /// Returns [`TableStatisticsError`] when the database cannot be read or holds no such table.
    pub async fn tuples(&self, table: TenantTable) -> Result<TupleCounts, TableStatisticsError> {
        let [live, dead] = self.counts(table, [PgStatUserTables::NLiveTup, PgStatUserTables::NDeadTup]).await?;
        Ok(TupleCounts { live, dead })
    }

    /// The rows inserted into and updated in `table` since the server's statistics were last reset, as the server
    /// counts them now.
    ///
    /// # Errors
    ///
    /// Returns [`TableStatisticsError`] when the database cannot be read or holds no such table.
    pub async fn changes(&self, table: TenantTable) -> Result<TupleChanges, TableStatisticsError> {
        let [inserted, updated, hot_updated] = self
            .counts(table, [PgStatUserTables::NTupIns, PgStatUserTables::NTupUpd, PgStatUserTables::NTupHotUpd])
            .await?;
        Ok(TupleChanges {
            inserted,
            updated,
            hot_updated,
        })
    }

    /// The counts `columns` of `pg_stat_user_tables` hold for `table`, in the order given.
    async fn counts<const N: usize>(&self, table: TenantTable, columns: [PgStatUserTables; N]) -> Result<[u64; N], TableStatisticsError> {
        let name: &'static str = table.into();
        let statement = Query::select()
            .columns(columns)
            .from(PgStatUserTables::Table)
            .and_where(Expr::col(PgStatUserTables::Schemaname).eq(LIVE_SCHEMA))
            .and_where(Expr::col(PgStatUserTables::Relname).eq(name))
            .to_owned();
        let row = statement
            .to_query()
            .fetch_optional(&self.pool)
            .await?
            .ok_or(TableStatisticsError::NoTable(table))?;
        let mut counts = [0; N];
        for (count, column) in counts.iter_mut().zip(columns) {
            let value: i64 = row.try_get(column.unquoted())?;
            *count = u64::try_from(value).map_err(|_| TableStatisticsError::NegativeCount(value))?;
        }
        Ok(counts)
    }

    /// Vacuums and analyses `table`, as autovacuum would once enough of it changed, which marks every page whose rows
    /// every transaction sees all-visible and resets the table's counts of changes since its last vacuum.
    ///
    /// # Errors
    ///
    /// Returns [`TableStatisticsError::Server`] when the server cannot be reached or refuses the vacuum.
    pub async fn vacuum(&self, table: TenantTable) -> Result<(), TableStatisticsError> {
        let name: &'static str = table.into();
        vacuum_analyze(Alias::new(LIVE_SCHEMA), Alias::new(name)).to_query().execute(&self.pool).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::table_statistics::{TenantTable, TupleChanges, TupleCounts};
    use googletest::prelude::*;

    #[gtest]
    fn a_table_with_a_tenth_of_its_rows_dead_is_not_below_ten_percent() {
        expect_that!(TupleCounts { live: 90, dead: 10 }.dead_share_below(10), eq(false));
    }

    #[gtest]
    fn a_vacuumed_table_is_below_any_share() {
        expect_that!(TupleCounts { live: 48_000, dead: 0 }.dead_share_below(10), eq(true));
    }

    #[gtest]
    fn an_empty_table_has_no_dead_share() {
        expect_that!(TupleCounts { live: 0, dead: 0 }.dead_share_below(10), eq(true));
    }

    #[gtest]
    fn the_table_name_is_the_relation_name() {
        let name: &'static str = TenantTable::CurrentAttributes.into();
        expect_that!(name, eq("current_attributes"));
    }

    #[gtest]
    fn the_identity_and_membership_tables_are_named_as_their_relations() {
        let entities: &'static str = TenantTable::Entities.into();
        let members: &'static str = TenantTable::EntityTypeMembers.into();
        expect_that!(entities, eq("entities"));
        expect_that!(members, eq("entity_type_members"));
    }

    #[gtest]
    fn the_changes_read_as_inserted_updated_and_heap_only() {
        let changes = TupleChanges {
            inserted: 40,
            updated: 3,
            hot_updated: 1,
        };
        expect_that!(changes.to_string(), eq("40 inserted, 3 updated (1 heap-only)"));
    }
}
