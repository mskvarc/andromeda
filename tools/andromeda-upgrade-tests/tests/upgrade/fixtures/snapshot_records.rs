//! A Snapshot as a sealed release stored it: its control record and
//! preparation row in `public`, and its branch schema built by the branch
//! migrations the release sealed.

use crate::fixtures::{
    statements::{insert, insert_returning, instant, json_document, name, smallint},
    test_error::UpgradeTestError,
};
use andromeda_context_space::{snapshot_branch::SnapshotBranch, snapshot_key::SnapshotKey};
use andromeda_postgresql_seaquery::{
    cast::cast,
    pg_array::nullable_array,
    pg_type::PostgresType,
    statement::Statement,
    unnest::{UnnestAliased, UnnestColumn, unnest_call},
};
use andromeda_upgrade_tests::{release_schema::SealedRelease, upgrade_database::UpgradeDatabase};
use sea_query::{Expr, ExprTrait, Order, Query, SimpleExpr};
use sonic_rs::{Value, json};
use sqlx::PgPool;

/// When every seeded Snapshot was created.
const CREATED_AT: &str = "2025-01-27T21:00:00Z";

/// When every seeded Snapshot expires: long after any rehearsal ends.
const EXPIRES_AT: &str = "2125-01-27T21:00:00Z";

/// The control records one statement of [`insert_lifetime_records`] writes.
const RECORDS_PER_STATEMENT: usize = 50_000;

/// The stored status of a Snapshot whose preparation succeeded.
const SUCCESS: i16 = 2;

/// The stored status of a Snapshot still preparing.
const PREPARING: i16 = 1;

/// Writes the Snapshot `id` as `release` stored it, published when `branch` is
/// the published branch and still preparing otherwise, builds that branch
/// schema at the branch migrations `release` sealed, and returns its key.
pub(crate) async fn insert_snapshot(
    database: &UpgradeDatabase,
    id: &str,
    branch: SnapshotBranch,
    release: SealedRelease,
) -> Result<SnapshotKey, UpgradeTestError> {
    let raw_key = insert_returning::<i64>(
        database.pool(),
        "snapshots",
        "snapshot_key",
        vec![
            ("id", Expr::val(id)),
            ("created_at", instant(CREATED_AT)),
            ("expires_at", instant(EXPIRES_AT)),
            ("query_context", json_document(&json!({}))),
        ],
    )
    .await?;
    let status = match branch {
        SnapshotBranch::Published => SUCCESS,
        SnapshotBranch::Staging => PREPARING,
    };
    insert(database.pool(), "snapshot_preparation", preparation_row(raw_key, status, release)).await?;
    let key = SnapshotKey::try_from(raw_key)?;
    database.build_branch_schema(key, branch, release.last_migration()).await?;
    Ok(key)
}

/// Writes the control record of each Snapshot of `records`, an identifier
/// and the `snapshotLifetime` text a sealed release stored for it, with no
/// preparation row and no branch schema: converting a stored lifetime reads
/// the control record alone.
pub(crate) async fn insert_lifetime_records(pool: &PgPool, records: &[(String, Option<String>)]) -> Result<(), UpgradeTestError> {
    for batch in records.chunks(RECORDS_PER_STATEMENT) {
        let columns = [
            UnnestColumn::new(name("record_id"), PostgresType::TextArray),
            UnnestColumn::new(name("record_lifetime"), PostgresType::TextArray),
        ];
        let source = name("lifetime_records");
        let ids = nullable_array(batch.iter().map(|(id, _)| Some(id.clone())));
        let lifetimes = nullable_array(batch.iter().map(|(_, lifetime)| lifetime.clone()));
        let rows = Query::select()
            .expr(Expr::col((source.clone(), name("record_id"))))
            .expr(instant(CREATED_AT))
            .expr(instant(EXPIRES_AT))
            .expr(json_document(&json!({})))
            .expr(Expr::col((source.clone(), name("record_lifetime"))))
            .from_function(unnest_call([(&columns[0], ids), (&columns[1], lifetimes)]), source.clone())
            .to_owned();
        let statement = Query::insert()
            .into_table(name("snapshots"))
            .columns([
                name("id"),
                name("created_at"),
                name("expires_at"),
                name("query_context"),
                name("snapshot_lifetime"),
            ])
            .select_from(rows)?
            .to_owned();
        UnnestAliased::new(statement).with_columns(source, &columns).to_query().execute(pool).await?;
    }
    Ok(())
}

/// The preparation row of the Snapshot keyed `raw_key` as `release` wrote it.
/// v1.0.0 recorded the branch schema's version beside the status; every later
/// release migrates every branch in lockstep with `public`, so its row holds
/// none.
fn preparation_row(raw_key: i64, status: i16, release: SealedRelease) -> Vec<(&'static str, SimpleExpr)> {
    let mut row = vec![("snapshot_key", Expr::val(raw_key)), ("status", smallint(status))];
    match release {
        SealedRelease::V1_0_0 => row.push(("branch_schema_version", Expr::val(release.last_branch_migration().get()))),
        SealedRelease::V1_1_0 | SealedRelease::V1_1_1 | SealedRelease::V1_1_2 => {}
    }
    row
}

/// Stores `queries` and `temporal_queries`, each a JSON array of clause 5.2.23
/// Queries, as the queries and the temporal queries v1.0.0 captured the
/// Snapshot `id` by.
pub(crate) async fn store_v1_0_0_snapshot_queries(pool: &PgPool, id: &str, queries: &Value, temporal_queries: &Value) -> Result<(), UpgradeTestError> {
    let update = Query::update()
        .table(name("snapshots"))
        .values([
            (name("snapshot_queries"), json_document(queries)),
            (name("snapshot_temporal_queries"), json_document(temporal_queries)),
        ])
        .and_where(Expr::col(name("id")).eq(id))
        .to_owned();
    update.to_query().execute(pool).await?;
    Ok(())
}

/// The key of the Snapshot `id`.
pub(crate) async fn snapshot_key_of(pool: &PgPool, id: &str) -> Result<SnapshotKey, UpgradeTestError> {
    let select = Query::select()
        .column(name("snapshot_key"))
        .from(name("snapshots"))
        .and_where(Expr::col(name("id")).eq(id))
        .to_owned();
    Ok(SnapshotKey::try_from(select.to_query_scalar::<i64>().fetch_one(pool).await?)?)
}

/// The columns of `snapshot_preparation`, in their order.
pub(crate) async fn snapshot_preparation_columns(pool: &PgPool) -> Result<Vec<String>, UpgradeTestError> {
    let select = Query::select()
        .expr(cast(Expr::col(name("column_name")), PostgresType::Text))
        .from((name("information_schema"), name("columns")))
        .and_where(Expr::col(name("table_schema")).eq("public"))
        .and_where(Expr::col(name("table_name")).eq("snapshot_preparation"))
        .order_by(name("ordinal_position"), Order::Asc)
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_all(pool).await?)
}
