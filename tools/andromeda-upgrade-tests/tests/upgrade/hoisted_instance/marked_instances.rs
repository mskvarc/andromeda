//! A default `location` instance carries the mark after the upgrade, in the
//! live branch and in a Snapshot's, and no other instance does: not a
//! `location` instance with a `datasetId`, not the default instance of another
//! `GeoProperty`. Both instance geometry indexes then leave the marked rows out.

use crate::fixtures::{
    current_state::{insert_entity, insert_geometry_attribute, insert_located_entity_search, intern_attribute},
    database_catalog::index_definition_in,
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::name,
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_ngsi_ld_vocabulary::expanded::properties::{LOCATION, OBSERVATION_SPACE};
use andromeda_postgresql_branch::snapshot_schema_name;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Order, Query};
use sqlx::PgPool;

/// The Snapshot whose branch holds instances of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:hoisted";

/// The Entity holding a default `location`, one with a `datasetId` and a
/// default `observationSpace`.
const WITH_DEFAULT: &str = "urn:ngsi-ld:Vehicle:001";

/// The Entity holding a `location` instance with a `datasetId` alone.
const WITH_DATASET_ONLY: &str = "urn:ngsi-ld:Vehicle:002";

/// The `datasetId` the instances with one carry.
const DATASET: &str = "urn:ngsi-ld:Dataset:survey";

/// The two Entities of a branch and the dictionary keys of the two names.
struct Seeded {
    /// The Entity holding a default `location`.
    with_default: i64,
    /// The Entity holding a `location` instance with a `datasetId` alone.
    with_dataset_only: i64,
    /// The key of `location`.
    location: i32,
    /// The key of `observationSpace`.
    observation_space: i32,
}

/// What a branch holds of one instance: its Entity, its name, its grain and
/// whether it carries the mark.
type Instance = (i64, i32, String, bool);

/// Writes the two Entities and their instances into the branch `pool`
/// resolves to, the first of `type_key` with the search row its default
/// `location` was hoisted onto.
async fn seed(pool: &PgPool, type_key: i32, location: i32, observation_space: i32) -> Result<Seeded, UpgradeTestError> {
    let with_default = insert_entity(pool, WITH_DEFAULT).await?;
    let with_dataset_only = insert_entity(pool, WITH_DATASET_ONLY).await?;
    insert_located_entity_search(pool, with_default, &[type_key], location, "POINT(10 45)").await?;
    insert_geometry_attribute(pool, with_default, location, "", "POINT(10 45)").await?;
    insert_geometry_attribute(pool, with_default, location, DATASET, "POINT(11 46)").await?;
    insert_geometry_attribute(pool, with_default, observation_space, "", "POINT(10 45)").await?;
    insert_geometry_attribute(pool, with_dataset_only, location, DATASET, "POINT(12 47)").await?;
    Ok(Seeded {
        with_default,
        with_dataset_only,
        location,
        observation_space,
    })
}

/// The instances of the branch `pool` resolves to, by Entity, name and grain.
async fn instances(pool: &PgPool) -> Result<Vec<Instance>, UpgradeTestError> {
    let select = Query::select()
        .columns([name("entity_key"), name("attribute_name_key"), name("dataset_key"), name("is_hoisted")])
        .from(name("current_attributes"))
        .order_by(name("entity_key"), Order::Asc)
        .order_by(name("attribute_name_key"), Order::Asc)
        .order_by(name("dataset_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as::<Instance>().fetch_all(pool).await?)
}

/// The instances `seeded` wrote, in the order [`instances`] reads them, with
/// the mark the upgrade gives each: the default `location` of the first Entity
/// alone.
fn marked(seeded: &Seeded) -> Vec<Instance> {
    vec![
        (seeded.with_default, seeded.location, String::new(), true),
        (seeded.with_default, seeded.location, DATASET.to_owned(), false),
        (seeded.with_default, seeded.observation_space, String::new(), false),
        (seeded.with_dataset_only, seeded.location, DATASET.to_owned(), false),
    ]
}

/// The two instance geometry indexes of `schema` and the statements that
/// rebuild them once they leave the marked rows out.
fn unmarked_indexes(schema: &str) -> [(&'static str, String); 2] {
    let predicate = "WHERE ((value_geometry IS NOT NULL) AND (NOT is_hoisted))";
    [
        (
            "idx_ca_value_geometry",
            format!(
                "CREATE INDEX idx_ca_value_geometry ON {schema}.current_attributes USING gist (attribute_name_key, COALESCE(value_geometry_reach, value_geometry_valid, value_geometry)) {predicate}"
            ),
        ),
        (
            "idx_ca_entity_geometry",
            format!("CREATE INDEX idx_ca_entity_geometry ON {schema}.current_attributes USING btree (attribute_name_key, entity_key) {predicate}"),
        ),
    ]
}

/// Holds the indexes of `schema` to the statements that leave the marked rows
/// out.
async fn assert_indexes_leave_marked_rows_out(pool: &PgPool, schema: &str) -> Result<(), UpgradeTestError> {
    for (index, definition) in unmarked_indexes(schema) {
        assert_eq!(index_definition_in(pool, schema, index).await?, Some(definition), "{schema}.{index}");
    }
    Ok(())
}

async fn only_the_default_location_instances_of_the_live_branch_and_a_snapshot_are_marked_and_both_geometry_indexes_leave_them_out(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let location = intern_attribute(database.pool(), LOCATION.as_str()).await?;
    let observation_space = intern_attribute(database.pool(), OBSERVATION_SPACE.as_str()).await?;
    let live = seed(database.pool(), keys.store, location, observation_space).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = seed(&branch, keys.store, location, observation_space).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_eq!(instances(database.pool()).await?, marked(&live));
    assert_indexes_leave_marked_rows_out(database.pool(), "public").await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_eq!(instances(&branch).await?, marked(&captured));
    assert_indexes_leave_marked_rows_out(&branch, &snapshot_schema_name(snapshot, SnapshotBranch::Published)).await?;
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(
    only_the_default_location_instances_of_the_live_branch_and_a_snapshot_are_marked_and_both_geometry_indexes_leave_them_out
);
