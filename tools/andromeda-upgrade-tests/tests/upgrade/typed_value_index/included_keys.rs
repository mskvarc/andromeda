//! Each typed value index after the upgrade holds the Entity key and the
//! instance's expiry beside its key, and the string index the value kind as
//! well, in the live branch and in a Snapshot's, and an instance a sealed
//! release wrote reads back through the number index's columns, an instance
//! whose expiry has passed excepted.

use crate::fixtures::{
    current_state::{insert_entity, insert_expired_number_attribute, insert_number_attribute, intern_attribute},
    database_catalog::index_definition_in,
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::name,
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_postgresql_branch::snapshot_schema_name;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Query};
use sqlx::PgPool;

/// The Snapshot whose branch holds an instance of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:typed-values";

/// The Entity holding the standing number instance.
const VEHICLE: &str = "urn:ngsi-ld:Vehicle:001";

/// The Entity holding the number instance whose expiry has passed.
const EXPIRED_VEHICLE: &str = "urn:ngsi-ld:Vehicle:002";

/// The expiry of that instance, before any instant the tests run at.
const EXPIRED_AT: &str = "2025-01-28T00:00:00Z";

/// The name of the number instance.
const SPEED: &str = "https://example.org/speed";

/// Each typed value index and the columns it includes after the upgrade.
const INDEXES: [(&str, &str); 5] = [
    ("value_number", "entity_key, expires_at"),
    ("value_string", "entity_key, expires_at, value_kind"),
    ("value_boolean", "entity_key, expires_at"),
    ("value_date_time", "entity_key, expires_at"),
    ("value_uri", "entity_key, expires_at"),
];

/// The definition PostgreSQL reports for the typed value index over `column`
/// of `schema` once it includes `included`.
fn included(schema: &str, column: &str, included: &str) -> String {
    format!(
        "CREATE INDEX idx_ca_{column} ON {schema}.current_attributes USING btree (attribute_name_key, {column}) INCLUDE ({included}) WHERE ({column} IS NOT NULL)"
    )
}

/// Holds the five typed value indexes of `schema` to their included columns.
async fn assert_indexes_hold_the_entity_key(pool: &PgPool, schema: &str) -> Result<(), UpgradeTestError> {
    for (column, columns) in INDEXES {
        assert_eq!(
            index_definition_in(pool, schema, &format!("idx_ca_{column}")).await?,
            Some(included(schema, column, columns)),
            "{schema}.{column}"
        );
    }
    Ok(())
}

/// The Entity keys of the instances of `attribute` holding a number above 20
/// that have not expired, in the branch `pool` resolves to, as a term's
/// candidate read names them.
async fn keys_above_twenty(pool: &PgPool, attribute: i32) -> Result<Vec<i64>, UpgradeTestError> {
    let select = Query::select()
        .column(name("entity_key"))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("attribute_name_key")).eq(attribute))
        .and_where(Expr::col(name("value_number")).gt(20))
        .and_where(
            Expr::col(name("expires_at"))
                .is_null()
                .or(Expr::col(name("expires_at")).gt(Expr::current_timestamp())),
        )
        .to_owned();
    Ok(select.to_query_scalar::<i64>().fetch_all(pool).await?)
}

async fn every_typed_value_index_of_the_live_branch_and_a_snapshot_holds_the_entity_key_and_filters_by_the_expiry(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let speed = intern_attribute(database.pool(), SPEED).await?;
    let live = insert_entity(database.pool(), VEHICLE).await?;
    insert_number_attribute(database.pool(), live, speed, 0, &[]).await?;
    let lapsed = insert_entity(database.pool(), EXPIRED_VEHICLE).await?;
    insert_expired_number_attribute(database.pool(), lapsed, speed, EXPIRED_AT).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = insert_entity(&branch, VEHICLE).await?;
    insert_number_attribute(&branch, captured, speed, 0, &[]).await?;
    let captured_lapsed = insert_entity(&branch, EXPIRED_VEHICLE).await?;
    insert_expired_number_attribute(&branch, captured_lapsed, speed, EXPIRED_AT).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_indexes_hold_the_entity_key(database.pool(), "public").await?;
    assert_eq!(keys_above_twenty(database.pool(), speed).await?, vec![live]);
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_indexes_hold_the_entity_key(&branch, &snapshot_schema_name(snapshot, SnapshotBranch::Published)).await?;
    assert_eq!(keys_above_twenty(&branch, speed).await?, vec![captured]);
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(every_typed_value_index_of_the_live_branch_and_a_snapshot_holds_the_entity_key_and_filters_by_the_expiry);
