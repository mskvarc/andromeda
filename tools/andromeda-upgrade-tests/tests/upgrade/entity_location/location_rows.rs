//! Each located Entity has a location row after the upgrade, in the live
//! branch and in a Snapshot's, holding its type keys and the `location` its
//! search row held, repaired where the written one is invalid. The hoisted
//! instance row of the geometry kind then holds the geometry it held as
//! written in `hoisted_geometry` and nothing in the columns the instance
//! geometry indexes name, and the hoisted row of a `location` written as a
//! JSON string (clause 4.7.2) holds the geometry the string encodes there
//! too, under the geometry kind.

use crate::fixtures::{
    current_state::{
        insert_entity,
        insert_hoisted_encoded_geometry_attribute,
        insert_hoisted_geometry_attribute,
        insert_located_entity_search,
        intern_attribute,
    },
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::name,
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_seaquery::{postgis::st_as_ewkb, statement::Statement};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Order, Query};
use sqlx::PgPool;

/// The Snapshot whose branch holds located Entities of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:located";

/// The Entity whose `location` is a valid geometry.
const VALID: &str = "urn:ngsi-ld:Vehicle:valid";

/// The Entity whose `location` is an invalid geometry.
const INVALID: &str = "urn:ngsi-ld:Vehicle:invalid";

/// The Entity whose `location` is written as a JSON string.
const ENCODED: &str = "urn:ngsi-ld:Vehicle:encoded";

/// A valid `location`, as `ST_GeomFromText` reads it.
const VALID_WKT: &str = "POINT(10 45)";

/// A bow-tie whose two edges cross, so the release held its `ST_MakeValid`
/// form on the search row and beside it on the instance row. Its edges are
/// short enough that neither row held a great-circle reach.
const INVALID_WKT: &str = "POLYGON((0 0,0.001 0.001,0.001 0,0 0.001,0 0))";

/// A `location` written as a JSON string.
const ENCODED_TEXT: &str = r#"{"type": "Point", "coordinates": [1.5, 2.5]}"#;

/// The geometry [`ENCODED_TEXT`] parses into, as `ST_GeomFromText` reads it.
const ENCODED_WKT: &str = "POINT(1.5 2.5)";

/// The three Entities of a branch.
struct Seeded {
    /// The Entity whose `location` is valid.
    valid: i64,
    /// The Entity whose `location` is invalid.
    invalid: i64,
    /// The Entity whose `location` is written as a JSON string.
    encoded: i64,
}

/// What a branch held before the upgrade.
struct Released {
    /// Each search row's `location` as EWKB, by Entity.
    search_locations: Vec<(i64, Vec<u8>)>,
    /// Each default `location` instance row's `value_geometry` as EWKB, by
    /// Entity, `None` for the one of the string kind.
    instance_geometries: Vec<(i64, Option<Vec<u8>>)>,
}

impl Released {
    /// The `value_geometry` the instance row of `entity` held, as EWKB.
    fn geometry_of(&self, entity: i64) -> Option<Vec<u8>> {
        self.instance_geometries
            .iter()
            .find(|(held_by, _)| *held_by == entity)
            .and_then(|(_, geometry)| geometry.clone())
    }

    /// The `location` the search row of `entity` held, as EWKB.
    fn search_location_of(&self, entity: i64) -> Option<Vec<u8>> {
        self.search_locations
            .iter()
            .find(|(held_by, _)| *held_by == entity)
            .map(|(_, location)| location.clone())
    }
}

/// What a location row holds: its Entity, its `location` as EWKB and its type
/// keys.
type LocationRow = (i64, Vec<u8>, Vec<i32>);

/// What a hoisted instance row holds: its Entity, its value kind, its string,
/// its `hoisted_geometry` as EWKB, and whether it holds any column the
/// instance geometry indexes name.
type HoistedRow = (i64, i16, Option<String>, Option<Vec<u8>>, bool);

/// Writes the three Entities of `type_key`, their search rows and their
/// default `location` instances into the branch `pool` resolves to, as
/// `release` wrote them.
async fn seed(pool: &PgPool, release: SealedRelease, type_key: i32, location: i32) -> Result<Seeded, UpgradeTestError> {
    let valid = insert_entity(pool, VALID).await?;
    let invalid = insert_entity(pool, INVALID).await?;
    let encoded = insert_entity(pool, ENCODED).await?;
    for (entity, wkt) in [(valid, VALID_WKT), (invalid, INVALID_WKT)] {
        insert_located_entity_search(pool, entity, &[type_key], location, wkt).await?;
        insert_hoisted_geometry_attribute(pool, release, entity, location, wkt).await?;
    }
    insert_located_entity_search(pool, encoded, &[type_key], location, ENCODED_WKT).await?;
    insert_hoisted_encoded_geometry_attribute(pool, release, encoded, location, ENCODED_TEXT).await?;
    Ok(Seeded { valid, invalid, encoded })
}

/// What the branch `pool` resolves to holds before the upgrade.
async fn released(pool: &PgPool) -> Result<Released, UpgradeTestError> {
    let search_locations = Query::select()
        .column(name("entity_key"))
        .expr(st_as_ewkb(Expr::col(name("location"))))
        .from(name("entity_search"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned()
        .to_query_as::<(i64, Vec<u8>)>()
        .fetch_all(pool)
        .await?;
    let instance_geometries = Query::select()
        .column(name("entity_key"))
        .expr(st_as_ewkb(Expr::col(name("value_geometry"))))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("dataset_key")).eq(""))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned()
        .to_query_as::<(i64, Option<Vec<u8>>)>()
        .fetch_all(pool)
        .await?;
    Ok(Released {
        search_locations,
        instance_geometries,
    })
}

/// The location rows of the branch `pool` resolves to, by Entity.
async fn location_rows(pool: &PgPool) -> Result<Vec<LocationRow>, UpgradeTestError> {
    let select = Query::select()
        .column(name("entity_key"))
        .expr(st_as_ewkb(Expr::col(name("location"))))
        .column(name("entity_type_name_keys"))
        .from(name("entity_location"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as::<LocationRow>().fetch_all(pool).await?)
}

/// The hoisted instance rows of the branch `pool` resolves to, by Entity.
async fn hoisted_rows(pool: &PgPool) -> Result<Vec<HoistedRow>, UpgradeTestError> {
    let holds_indexed_geometry = Expr::col(name("value_geometry"))
        .is_not_null()
        .or(Expr::col(name("value_geometry_valid")).is_not_null())
        .or(Expr::col(name("value_geometry_reach")).is_not_null());
    let select = Query::select()
        .columns([name("entity_key"), name("value_kind"), name("value_string")])
        .expr(st_as_ewkb(Expr::col(name("hoisted_geometry"))))
        .expr(holds_indexed_geometry)
        .from(name("current_attributes"))
        .and_where(Expr::col(name("is_hoisted")))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as::<HoistedRow>().fetch_all(pool).await?)
}

/// The location rows `released` gives after the upgrade: each search row's
/// `location`, byte for byte, beside the type keys.
fn located(released: &Released, type_key: i32) -> Vec<LocationRow> {
    released
        .search_locations
        .iter()
        .map(|(entity, location)| (*entity, location.clone(), vec![type_key]))
        .collect()
}

/// The hoisted instance rows `seeded` holds after the upgrade, each of the
/// geometry kind (code 4) and holding nothing in the indexed columns: the
/// geometry each row held, byte for byte, and for the row of the string the
/// geometry the string encodes, which its search row held.
fn hoisted(seeded: &Seeded, released: &Released) -> Vec<HoistedRow> {
    vec![
        (seeded.valid, 4, None, released.geometry_of(seeded.valid), false),
        (seeded.invalid, 4, None, released.geometry_of(seeded.invalid), false),
        (seeded.encoded, 4, None, released.search_location_of(seeded.encoded), false),
    ]
}

/// Checks the branch `pool` resolves to against what it held before the
/// upgrade.
async fn assert_moved(pool: &PgPool, seeded: &Seeded, released: &Released, type_key: i32) -> Result<(), UpgradeTestError> {
    assert_eq!(released.search_locations.len(), 3, "every seeded search row holds a location");
    assert!(
        released.geometry_of(seeded.valid).is_some() && released.geometry_of(seeded.invalid).is_some(),
        "every seeded instance of the geometry kind holds its geometry"
    );
    assert_eq!(location_rows(pool).await?, located(released, type_key));
    assert_eq!(hoisted_rows(pool).await?, hoisted(seeded, released));
    Ok(())
}

async fn every_located_entity_keeps_its_search_location_and_its_written_geometry_in_both_branches(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let location = intern_attribute(database.pool(), LOCATION.as_str()).await?;
    let live = seed(database.pool(), release, keys.store, location).await?;
    let live_released = released(database.pool()).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = seed(&branch, release, keys.store, location).await?;
    let captured_released = released(&branch).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_moved(database.pool(), &live, &live_released, keys.store).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_moved(&branch, &captured, &captured_released, keys.store).await?;
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(every_located_entity_keeps_its_search_location_and_its_written_geometry_in_both_branches);
