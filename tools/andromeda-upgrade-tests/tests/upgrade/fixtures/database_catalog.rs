//! What the server's catalogue and a tenant database's own bookkeeping say
//! about a database: whether it is a template, whether it is valid, which
//! database it is, how many sessions hold it, when its schema was stamped and
//! when its migrations were applied, the catalogue row an unfinished `DROP
//! DATABASE` leaves, which schemas it holds and which of its constraints are
//! validated.

use crate::fixtures::{statements::name, test_error::UpgradeTestError};
use andromeda_ngsi_ld_lexicon::tenant_database_name::TenantDatabaseName;
use andromeda_postgresql_context_store::migration_set::tenant::TENANT_LEDGER;
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_type::PostgresType,
    statement::Statement,
    system_catalog::{INVALID_DATABASE_CONNECTION_LIMIT, PgDatabase, PgStatActivity},
};
use sea_query::{Expr, ExprTrait, Func, Order, Query};
use sqlx::PgPool;

/// Whether the database `database` is marked a template and whether it admits
/// connections, `None` when the server holds no such database.
pub(crate) async fn template_flags(pool: &PgPool, database: &TenantDatabaseName) -> Result<Option<(bool, bool)>, UpgradeTestError> {
    let select = Query::select()
        .columns([PgDatabase::Datistemplate, PgDatabase::Datallowconn])
        .from(PgDatabase::Table)
        .and_where(Expr::col(PgDatabase::Datname).eq(database.as_str()))
        .to_owned();
    Ok(select.to_query_as::<(bool, bool)>().fetch_optional(pool).await?)
}

/// The connection limit the catalogue records for the database `database`,
/// [`INVALID_DATABASE_CONNECTION_LIMIT`] once it is invalid, `None` when the
/// server holds no such database.
pub(crate) async fn connection_limit(pool: &PgPool, database: &TenantDatabaseName) -> Result<Option<i32>, UpgradeTestError> {
    let select = Query::select()
        .column(PgDatabase::Datconnlimit)
        .from(PgDatabase::Table)
        .and_where(Expr::col(PgDatabase::Datname).eq(database.as_str()))
        .to_owned();
    Ok(select.to_query_scalar::<i32>().fetch_optional(pool).await?)
}

/// Marks the database `database` invalid, as a `DROP DATABASE` the server
/// stopped part way, by a restart or a terminated session, leaves it.
pub(crate) async fn mark_invalid(pool: &PgPool, database: &TenantDatabaseName) -> Result<(), UpgradeTestError> {
    Query::update()
        .table(PgDatabase::Table)
        .value(PgDatabase::Datconnlimit, INVALID_DATABASE_CONNECTION_LIMIT)
        .and_where(Expr::col(PgDatabase::Datname).eq(database.as_str()))
        .to_owned()
        .to_query()
        .execute(pool)
        .await?;
    Ok(())
}

/// How many sessions are connected to the database `database`, background
/// workers included.
pub(crate) async fn sessions_on(pool: &PgPool, database: &TenantDatabaseName) -> Result<i64, UpgradeTestError> {
    let select = Query::select()
        .expr(Func::count(Expr::col(PgStatActivity::Pid)))
        .from(PgStatActivity::Table)
        .and_where(Expr::col(PgStatActivity::Datname).eq(database.as_str()))
        .to_owned();
    Ok(select.to_query_scalar::<i64>().fetch_one(pool).await?)
}

/// The object identifier of the database `database` as text, `None` when the
/// server holds no such database. A database dropped and created again under
/// the same name gets another.
pub(crate) async fn database_oid(pool: &PgPool, database: &TenantDatabaseName) -> Result<Option<String>, UpgradeTestError> {
    let select = Query::select()
        .expr(cast(Expr::col(name("oid")), PostgresType::Text))
        .from(PgDatabase::Table)
        .and_where(Expr::col(PgDatabase::Datname).eq(database.as_str()))
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_optional(pool).await?)
}

/// The instant the schema stamp of the database `pool` reaches carries, as
/// text.
pub(crate) async fn stamp_instant(pool: &PgPool) -> Result<String, UpgradeTestError> {
    let select = Query::select()
        .expr(cast(Expr::col(name("applied_at")), PostgresType::Text))
        .from(name("schema_metadata"))
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_one(pool).await?)
}

/// The instant the tenant ledger of the database `pool` reaches records its
/// first migration applied at, as text. A copy keeps the instant its template
/// recorded.
pub(crate) async fn first_migration_applied_at(pool: &PgPool) -> Result<String, UpgradeTestError> {
    migration_applied_at(pool, Order::Asc).await
}

/// The instant the tenant ledger of the database `pool` reaches records its
/// last migration applied at, as text.
pub(crate) async fn last_migration_applied_at(pool: &PgPool) -> Result<String, UpgradeTestError> {
    migration_applied_at(pool, Order::Desc).await
}

/// The instant the tenant ledger records the migration first in `order`
/// applied at.
async fn migration_applied_at(pool: &PgPool, order: Order) -> Result<String, UpgradeTestError> {
    let select = Query::select()
        .expr(cast(Expr::col(name("installed_on")), PostgresType::Text))
        .from(name(TENANT_LEDGER))
        .order_by(name("version"), order)
        .limit(1)
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_one(pool).await?)
}

/// The statement that rebuilds the index `index` of `schema`, `None` when the
/// schema holds no such index.
pub(crate) async fn index_definition_in(pool: &PgPool, schema: &str, index: &str) -> Result<Option<String>, UpgradeTestError> {
    let select = Query::select()
        .column(name("indexdef"))
        .from(name("pg_indexes"))
        .and_where(Expr::col(name("schemaname")).eq(schema))
        .and_where(Expr::col(name("indexname")).eq(index))
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_optional(pool).await?)
}

/// Whether each constraint named in `names` is validated, in name order, one
/// entry for every relation that holds it: a hypertable's chunks hold its
/// checks too.
pub(crate) async fn constraint_validations(pool: &PgPool, names: &[&str]) -> Result<Vec<bool>, UpgradeTestError> {
    let select = Query::select()
        .column(name("convalidated"))
        .from((name("pg_catalog"), name("pg_constraint")))
        .and_where(Expr::col(name("conname")).is_in(names.iter().copied()))
        .order_by(name("conname"), Order::Asc)
        .to_owned();
    Ok(select.to_query_scalar::<bool>().fetch_all(pool).await?)
}

/// The schemas of the database named `schema`, none once it is dropped.
pub(crate) async fn schemas_named(pool: &PgPool, schema: &str) -> Result<Vec<String>, UpgradeTestError> {
    let select = Query::select()
        .column(name("nspname"))
        .from((name("pg_catalog"), name("pg_namespace")))
        .and_where(Expr::col(name("nspname")).eq(schema))
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_all(pool).await?)
}
