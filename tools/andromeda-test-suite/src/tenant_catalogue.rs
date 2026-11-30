//! The tenant registry and the database catalogue of the PostgreSQL server one broker owns, read and written over a
//! direct connection with the server's administrative login.
//!
//! A provisional tenant, one whose database holds no information yet, appears in no answer of the broker, so the
//! registry row in the platform database is where a test learns its database. The catalogue says whether the server
//! still holds that database, and takes the mark an unfinished `DROP DATABASE` leaves on one.

use crate::{
    config::{BrokerRole, SuiteConfig},
    config_error::ConfigError,
    database_name::DatabaseName,
};
use andromeda_postgresql_schema::tenancy::Tenants;
use andromeda_postgresql_seaquery::{
    statement::Statement,
    system_catalog::{INVALID_DATABASE_CONNECTION_LIMIT, PgDatabase},
};
use ngsi_ld::model::Tenant;
use sea_query::{Expr, ExprTrait, Query, SelectStatement, UpdateStatement};
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::time::Duration;

/// The longest a read or write waits for its one connection.
const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the registry or the catalogue could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum TenantCatalogueError {
    /// The stack names no server for the broker.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The server could not be reached or the statement failed.
    #[error("the PostgreSQL server could not be read or written")]
    Server(#[from] sqlx::Error),
}

/// A direct connection to the platform database of one broker's server.
#[derive(Debug, Clone)]
pub struct TenantCatalogue {
    /// One connection, opened on first use.
    pool: PgPool,
}

impl TenantCatalogue {
    /// The server of the broker of `role`.
    ///
    /// # Errors
    ///
    /// Returns [`TenantCatalogueError::Config`] when the stack names no such server.
    pub fn of(role: BrokerRole) -> Result<TenantCatalogue, TenantCatalogueError> {
        let config = SuiteConfig::get().map_err(Clone::clone)?;
        let server = config.servers().server(role)?;
        let pool = PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_lazy(server.as_str())?;
        Ok(TenantCatalogue { pool })
    }

    /// The database the registry holds for `tenant`, provisional or established, `None` while it holds no row for it.
    ///
    /// # Errors
    ///
    /// Returns [`TenantCatalogueError::Server`] when the registry cannot be read.
    pub async fn registered_database(&self, tenant: &Tenant) -> Result<Option<DatabaseName>, TenantCatalogueError> {
        let database: Option<String> = registered_database_statement(tenant).to_query_scalar().fetch_optional(&self.pool).await?;
        Ok(database.map(DatabaseName::from))
    }

    /// Whether the server holds `database`, valid or not.
    ///
    /// # Errors
    ///
    /// Returns [`TenantCatalogueError::Server`] when the catalogue cannot be read.
    pub async fn holds(&self, database: &DatabaseName) -> Result<bool, TenantCatalogueError> {
        let held: Option<String> = held_database_statement(database).to_query_scalar().fetch_optional(&self.pool).await?;
        Ok(held.is_some())
    }

    /// Marks `database` invalid, as a `DROP DATABASE` the server stopped part way, by a restart or a terminated
    /// session, leaves it: the server refuses every new connection to it, and only another drop acts on it.
    ///
    /// # Errors
    ///
    /// Returns [`TenantCatalogueError::Server`] when the catalogue cannot be written.
    pub async fn mark_invalid(&self, database: &DatabaseName) -> Result<(), TenantCatalogueError> {
        invalidation_statement(database).to_query().execute(&self.pool).await?;
        Ok(())
    }
}

/// The database name of the registry row of `tenant`.
fn registered_database_statement(tenant: &Tenant) -> SelectStatement {
    Query::select()
        .column(Tenants::DatabaseName)
        .from(Tenants::Table)
        .and_where(Expr::col(Tenants::Name).eq(AsRef::<str>::as_ref(tenant)))
        .to_owned()
}

/// The catalogue row of `database`, whatever state it is in.
fn held_database_statement(database: &DatabaseName) -> SelectStatement {
    Query::select()
        .column(PgDatabase::Datname)
        .from(PgDatabase::Table)
        .and_where(Expr::col(PgDatabase::Datname).eq(database.as_str()))
        .to_owned()
}

/// The catalogue write that leaves `database` as an unfinished drop leaves it.
fn invalidation_statement(database: &DatabaseName) -> UpdateStatement {
    Query::update()
        .table(PgDatabase::Table)
        .value(PgDatabase::Datconnlimit, INVALID_DATABASE_CONNECTION_LIMIT)
        .and_where(Expr::col(PgDatabase::Datname).eq(database.as_str()))
        .to_owned()
}

#[cfg(test)]
mod tests {
    use crate::{
        database_name::DatabaseName,
        tenant_catalogue::{held_database_statement, invalidation_statement, registered_database_statement},
    };
    use googletest::prelude::*;
    use ngsi_ld::model::Tenant;
    use sea_query::PostgresQueryBuilder;

    fn acme_database() -> DatabaseName {
        DatabaseName::from("andromeda_tenant_acme_0badc0de".to_owned())
    }

    #[gtest]
    fn the_database_of_a_tenant_is_read_from_its_registry_row_by_name() -> Result<()> {
        let tenant: Tenant = "acme".parse()?;
        verify_that!(
            registered_database_statement(&tenant).to_string(PostgresQueryBuilder),
            eq(r#"SELECT "database_name" FROM "tenants" WHERE "name" = 'acme'"#)
        )
    }

    #[gtest]
    fn a_held_database_is_read_from_the_catalogue_by_name() -> Result<()> {
        verify_that!(
            held_database_statement(&acme_database()).to_string(PostgresQueryBuilder),
            eq(r#"SELECT "datname" FROM "pg_database" WHERE "datname" = 'andromeda_tenant_acme_0badc0de'"#)
        )
    }

    /// `-2` is the connection limit PostgreSQL records for a database an unfinished `DROP DATABASE` left.
    #[gtest]
    fn a_database_is_marked_invalid_through_its_connection_limit() -> Result<()> {
        verify_that!(
            invalidation_statement(&acme_database()).to_string(PostgresQueryBuilder),
            eq(r#"UPDATE "pg_database" SET "datconnlimit" = -2 WHERE "datname" = 'andromeda_tenant_acme_0badc0de'"#)
        )
    }
}
