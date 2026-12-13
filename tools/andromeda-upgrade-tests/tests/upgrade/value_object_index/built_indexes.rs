//! Both value object indexes exist after the upgrade, keyed by attribute, in
//! the live branch and in a Snapshot's: one over the instances whose value
//! kind is Object, one over the Property instances holding a JSON literal.
//! Each branch holds a structured value, a JSON literal, an array holding a
//! literal and a number, so each index is built over rows its predicate takes
//! and rows it leaves out.

use crate::fixtures::{
    current_state::{insert_entity, insert_number_attribute, insert_value_object_attribute, intern_attribute},
    database_catalog::index_definition_in,
    rehearsal::at,
    snapshot_records::insert_snapshot,
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_postgresql_branch::snapshot_schema_name;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::json;
use sqlx::PgPool;

/// The Snapshot whose branch holds instances of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:value-objects";

/// The name of every seeded instance.
const READING: &str = "https://example.org/reading";

/// Writes one Entity per value shape into the branch `pool` resolves to.
async fn seed(pool: &PgPool, reading: i32) -> Result<(), UpgradeTestError> {
    let structured = insert_entity(pool, "urn:ngsi-ld:Sensor:structured").await?;
    insert_value_object_attribute(pool, structured, reading, &json!({"https://example.org/level": [{"@value": 3}]})).await?;
    let literal = insert_entity(pool, "urn:ngsi-ld:Sensor:literal").await?;
    insert_value_object_attribute(pool, literal, reading, &json!({"@type": "@json", "@value": {"a": 1}})).await?;
    let listed = insert_entity(pool, "urn:ngsi-ld:Sensor:listed").await?;
    insert_value_object_attribute(pool, listed, reading, &json!([{"@type": "@json", "@value": 4}, {"@value": 7}])).await?;
    let number = insert_entity(pool, "urn:ngsi-ld:Sensor:number").await?;
    insert_number_attribute(pool, number, reading, 0, &[]).await?;
    Ok(())
}

/// The two value object indexes of `schema` and the statements that rebuild
/// them.
fn value_object_indexes(schema: &str) -> [(&'static str, String); 2] {
    [
        (
            "idx_ca_object_kind",
            format!("CREATE INDEX idx_ca_object_kind ON {schema}.current_attributes USING btree (attribute_name_key) WHERE (value_kind = 5)"),
        ),
        (
            "idx_ca_json_literal",
            format!(
                "CREATE INDEX idx_ca_json_literal ON {schema}.current_attributes USING btree (attribute_name_key) WHERE ((attribute_kind = 1) AND (value_object @> '{{\"@type\": \"@json\"}}'::jsonb))"
            ),
        ),
    ]
}

/// Holds the value object indexes of `schema` to their definitions.
async fn assert_value_object_indexes(pool: &PgPool, schema: &str) -> Result<(), UpgradeTestError> {
    for (index, definition) in value_object_indexes(schema) {
        assert_eq!(index_definition_in(pool, schema, index).await?, Some(definition), "{schema}.{index}");
    }
    Ok(())
}

async fn both_value_object_indexes_are_built_by_attribute_in_the_live_branch_and_a_snapshot(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let reading = intern_attribute(database.pool(), READING).await?;
    seed(database.pool(), reading).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    seed(&branch, reading).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_value_object_indexes(database.pool(), "public").await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_value_object_indexes(&branch, &snapshot_schema_name(snapshot, SnapshotBranch::Published)).await?;
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(both_value_object_indexes_are_built_by_attribute_in_the_live_branch_and_a_snapshot);
