//! Each located Entity has a location row after the upgrade, in the live
//! branch and in a Snapshot's, holding its type keys and its `location` as
//! written: a valid geometry as the search row held it, an invalid one beside
//! the repaired form the search row held. The hoisted instance row of the
//! geometry kind then holds no geometry, and the hoisted row of a `location`
//! written as a JSON string (clause 4.7.2) keeps its string.

use crate::fixtures::{
    current_state::{insert_encoded_geometry_attribute, insert_entity, insert_geometry_attribute, insert_located_entity_search, intern_attribute},
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::name,
    test_error::UpgradeTestError,
};
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_seaquery::{postgis::st_as_text, statement::Statement};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Func, Order, Query};
use sqlx::PgPool;

/// The Snapshot whose branch holds located Entities of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:located";

/// The Entity whose `location` is a valid geometry.
const VALID: &str = "urn:ngsi-ld:Vehicle:valid";

/// The Entity whose `location` is an invalid geometry.
const INVALID: &str = "urn:ngsi-ld:Vehicle:invalid";

/// The Entity whose `location` is written as a JSON string.
const ENCODED: &str = "urn:ngsi-ld:Vehicle:encoded";

/// A valid `location`, as `ST_AsText` spells it.
const VALID_WKT: &str = "POINT(10 45)";

/// A bow-tie whose two edges cross, so the release held its `ST_MakeValid`
/// form on the search row and beside it on the instance row. Its edges are
/// short enough that neither row held a great-circle reach.
const INVALID_WKT: &str = "POLYGON((0 0,0.001 0.001,0.001 0,0 0.001,0 0))";

/// A `location` written as a JSON string.
const ENCODED_TEXT: &str = r#"{"type": "Point", "coordinates": [1.5, 2.5]}"#;

/// The geometry [`ENCODED_TEXT`] parses into, as `ST_AsText` spells it.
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

/// What a location row holds: its Entity, its `location` as written, whether
/// it holds the written one beside a repaired one, and its type keys.
type LocationRow = (i64, String, bool, Vec<i32>);

/// What a hoisted instance row holds: its Entity, its value kind, its string,
/// and whether it holds a geometry column.
type HoistedRow = (i64, i16, Option<String>, bool);

/// Writes the three Entities of `type_key`, their search rows and their
/// default `location` instances into the branch `pool` resolves to.
async fn seed(pool: &PgPool, type_key: i32, location: i32) -> Result<Seeded, UpgradeTestError> {
    let valid = insert_entity(pool, VALID).await?;
    let invalid = insert_entity(pool, INVALID).await?;
    let encoded = insert_entity(pool, ENCODED).await?;
    for (entity, wkt) in [(valid, VALID_WKT), (invalid, INVALID_WKT)] {
        insert_located_entity_search(pool, entity, &[type_key], location, wkt).await?;
        insert_geometry_attribute(pool, entity, location, "", wkt).await?;
    }
    insert_located_entity_search(pool, encoded, &[type_key], location, ENCODED_WKT).await?;
    insert_encoded_geometry_attribute(pool, encoded, location, ENCODED_TEXT).await?;
    Ok(Seeded { valid, invalid, encoded })
}

/// The location rows of the branch `pool` resolves to, by Entity.
async fn location_rows(pool: &PgPool) -> Result<Vec<LocationRow>, UpgradeTestError> {
    let written = Func::coalesce([Expr::col(name("location_written")), Expr::col(name("location"))]);
    let select = Query::select()
        .column(name("entity_key"))
        .expr(st_as_text(written.into()))
        .expr(Expr::col(name("location_written")).is_not_null())
        .column(name("entity_type_name_keys"))
        .from(name("entity_location"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as::<LocationRow>().fetch_all(pool).await?)
}

/// The hoisted instance rows of the branch `pool` resolves to, by Entity.
async fn hoisted_rows(pool: &PgPool) -> Result<Vec<HoistedRow>, UpgradeTestError> {
    let holds_geometry = Expr::col(name("value_geometry"))
        .is_not_null()
        .or(Expr::col(name("value_geometry_valid")).is_not_null())
        .or(Expr::col(name("value_geometry_reach")).is_not_null());
    let select = Query::select()
        .columns([name("entity_key"), name("value_kind"), name("value_string")])
        .expr(holds_geometry)
        .from(name("current_attributes"))
        .and_where(Expr::col(name("is_hoisted")))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as::<HoistedRow>().fetch_all(pool).await?)
}

/// The location rows `seeded` holds after the upgrade: each `location` as
/// written, the invalid one beside its repaired form.
fn located(seeded: &Seeded, type_key: i32) -> Vec<LocationRow> {
    vec![
        (seeded.valid, VALID_WKT.to_owned(), false, vec![type_key]),
        (seeded.invalid, INVALID_WKT.to_owned(), true, vec![type_key]),
        (seeded.encoded, ENCODED_WKT.to_owned(), false, vec![type_key]),
    ]
}

/// The hoisted instance rows `seeded` holds after the upgrade: the geometry
/// kind (code 4) without a geometry, the string kind (code 2) as written.
fn hoisted(seeded: &Seeded) -> Vec<HoistedRow> {
    vec![
        (seeded.valid, 4, None, false),
        (seeded.invalid, 4, None, false),
        (seeded.encoded, 2, Some(ENCODED_TEXT.to_owned()), false),
    ]
}

async fn every_located_entity_of_the_live_branch_and_a_snapshot_reads_its_written_location_from_its_location_row(
    release: SealedRelease,
) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let location = intern_attribute(database.pool(), LOCATION.as_str()).await?;
    let live = seed(database.pool(), keys.store, location).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = seed(&branch, keys.store, location).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_eq!(location_rows(database.pool()).await?, located(&live, keys.store));
    assert_eq!(hoisted_rows(database.pool()).await?, hoisted(&live));
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_eq!(location_rows(&branch).await?, located(&captured, keys.store));
    assert_eq!(hoisted_rows(&branch).await?, hoisted(&captured));
    branch.close().await;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release!(every_located_entity_of_the_live_branch_and_a_snapshot_reads_its_written_location_from_its_location_row);
