//! Every Snapshot branch, published and staging alike, and the branches of
//! the platform database, which is also the default tenant's, convert their
//! strings as the live branch does. Every schema ends at the last migration
//! of its set, and no `encoded_geometry_conversion` schema remains.

use crate::{
    encoded_geometry::{
        converted::{ReadGeometry, current_instance, current_row, written_form},
        written::{FOOTPRINT, MEMBERED_POINT, MEMBERED_POLYGON, OUTLINE, POINT, POLYGON},
    },
    fixtures::{
        current_state::{insert_encoded_geometry_attribute, insert_entity, insert_number_attribute, intern_attribute},
        database_catalog::schemas_named,
        ledgers::{
            branch_applied_through,
            last_branch_migration,
            last_platform_migration,
            last_tenant_migration,
            platform_applied_through,
            public_applied_through,
        },
        rehearsal::{Keys, at, platform_at},
        snapshot_records::insert_snapshot,
        statements::read_column,
        test_error::UpgradeTestError,
        vocabulary::encoded_geometry_element,
    },
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sqlx::PgPool;

/// The schema the conversion functions live in.
const CONVERSION_SCHEMA: &str = "encoded_geometry_conversion";

/// The Entities a branch holds strings in.
#[derive(Debug, Clone, Copy)]
struct Seeded {
    /// The attribute key of the footprint.
    footprint: i32,
    /// The Entity whose footprint is written as a string.
    footprinted: i64,
    /// The Entity whose temperature has an outline written as a string.
    outlined: i64,
}

/// Writes an Entity whose footprint is the Polygon string and one whose
/// temperature has the Point string as its outline into the branch `pool`
/// resolves to.
async fn seed(pool: &PgPool, keys: Keys, footprint: i32, outline: i32) -> Result<Seeded, UpgradeTestError> {
    let footprinted = insert_entity(pool, "urn:ngsi-ld:Building:footprinted").await?;
    insert_encoded_geometry_attribute(pool, footprinted, footprint, MEMBERED_POLYGON).await?;
    let outlined = insert_entity(pool, "urn:ngsi-ld:Building:outlined").await?;
    insert_number_attribute(pool, outlined, keys.temperature, 0, &[encoded_geometry_element(0, outline, MEMBERED_POINT)]).await?;
    Ok(Seeded {
        footprint,
        footprinted,
        outlined,
    })
}

/// Holds the branch `pool` resolves to to its converted strings, the row of
/// the outline listed to be keyed again.
async fn assert_converted(pool: &PgPool, keys: Keys, seeded: Seeded) -> Result<(), UpgradeTestError> {
    let (geometry, _) = current_instance(pool, seeded.footprinted, seeded.footprint).await?;
    assert_eq!(geometry.form, written_form(POLYGON)?);
    assert_eq!(geometry.id(), Some("urn:ngsi-ld:Geometry:1"));
    let mut tree = current_row(pool, seeded.outlined, keys.temperature).await?.sub_attributes.into_iter();
    let outline = ReadGeometry::of(tree.next().expect("the outline is held").members.value)?;
    assert_eq!(outline.form, written_form(POINT)?);
    assert_eq!(outline.id(), Some("urn:ngsi-ld:Geometry:2"));
    assert_eq!(read_column::<i64>(pool, "sub_attribute_rekeys", "entity_key").await?, [seeded.outlined]);
    Ok(())
}

async fn every_snapshot_branch_converts_its_strings_as_the_live_branch_does(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let live = seed(database.pool(), keys, footprint, outline).await?;
    let published = insert_snapshot(&database, "urn:ngsi-ld:Snapshot:published", SnapshotBranch::Published, release).await?;
    let staging = insert_snapshot(&database, "urn:ngsi-ld:Snapshot:staging", SnapshotBranch::Staging, release).await?;
    let mut branches = Vec::new();
    for (key, branch) in [(published, SnapshotBranch::Published), (staging, SnapshotBranch::Staging)] {
        let pool = database.branch_pool(key, branch).await?;
        branches.push((key, branch, seed(&pool, keys, footprint, outline).await?));
        pool.close().await;
    }

    database.migrate_to_current().await?;

    assert_converted(database.pool(), keys, live).await?;
    assert_eq!(public_applied_through(database.pool()).await?, last_tenant_migration());
    for (key, branch, seeded) in branches {
        let pool = database.branch_pool(key, branch).await?;
        assert_converted(&pool, keys, seeded).await?;
        pool.close().await;
        assert_eq!(branch_applied_through(database.pool(), key, branch).await?, last_branch_migration());
    }
    assert_eq!(schemas_named(database.pool(), CONVERSION_SCHEMA).await?, Vec::<String>::new());
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(every_snapshot_branch_converts_its_strings_as_the_live_branch_does);

async fn the_platform_database_converts_the_strings_of_its_live_and_its_snapshot_branch(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = platform_at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let live = seed(database.pool(), keys, footprint, outline).await?;
    let snapshot = insert_snapshot(&database, "urn:ngsi-ld:Snapshot:default-tenant", SnapshotBranch::Published, release).await?;
    let pool = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = seed(&pool, keys, footprint, outline).await?;
    pool.close().await;

    database.migrate_platform_to_current().await?;

    assert_eq!(platform_applied_through(database.pool()).await?, last_platform_migration());
    assert_eq!(public_applied_through(database.pool()).await?, last_tenant_migration());
    assert_converted(database.pool(), keys, live).await?;
    let pool = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_converted(&pool, keys, captured).await?;
    pool.close().await;
    assert_eq!(
        branch_applied_through(database.pool(), snapshot, SnapshotBranch::Published).await?,
        last_branch_migration()
    );
    assert_eq!(schemas_named(database.pool(), CONVERSION_SCHEMA).await?, Vec::<String>::new());
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(the_platform_database_converts_the_strings_of_its_live_and_its_snapshot_branch);
