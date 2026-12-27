//! A default `location` written as a JSON string, hoisted onto its Entity's
//! search row, holds after the upgrade the geometry it encodes in
//! `hoisted_geometry` with its `bbox` and `id`, and nothing in the columns
//! the instance geometry indexes name. Its location row holds the geometry
//! the search row held.

use crate::{
    encoded_geometry::{
        converted::{ConvertedColumns, GeometryColumns, converted_columns, current_instance, written_form},
        written::{MEMBERED_POINT, POINT, POINT_WKT, point_members},
    },
    fixtures::{
        current_state::{insert_entity, insert_hoisted_encoded_geometry_attribute, insert_located_entity_search, intern_attribute},
        rehearsal::at,
        statements::{name, read_documents},
        test_error::UpgradeTestError,
    },
};
use andromeda_ngsi_ld_vocabulary::expanded::properties::LOCATION;
use andromeda_postgresql_seaquery::{postgis::st_as_ewkb, statement::Statement};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Query};
use sqlx::PgPool;

/// The `location` of the Entity `entity_key` as EWKB, read from `column` of
/// `table`.
async fn location_bytes(pool: &PgPool, table: &str, column: &str, entity_key: i64) -> Result<Vec<u8>, UpgradeTestError> {
    let select = Query::select()
        .expr(st_as_ewkb(Expr::col(name(column))))
        .from(name(table))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .to_owned();
    Ok(select.to_query_scalar::<Vec<u8>>().fetch_one(pool).await?)
}

async fn a_hoisted_location_string_holds_its_geometry_in_hoisted_geometry_and_its_location_row_is_kept(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let location = intern_attribute(database.pool(), LOCATION.as_str()).await?;
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Vehicle:encoded").await?;
    insert_located_entity_search(database.pool(), entity, &[keys.store], location, POINT_WKT).await?;
    insert_hoisted_encoded_geometry_attribute(database.pool(), release, entity, location, MEMBERED_POINT).await?;
    let searched = location_bytes(database.pool(), "entity_search", "location", entity).await?;

    database.migrate_to_current().await?;

    let expected = ConvertedColumns {
        value_kind: 4,
        holds_text: false,
        geometry_columns: GeometryColumns::HoistedGeometry,
        valid: None,
        stores_reach: false,
    };
    assert_eq!(converted_columns(database.pool(), entity, location).await?, expected);
    let members = read_documents(database.pool(), "current_attributes", "value_geometry_members", "entity_key", None).await?;
    assert_eq!(members, [Some(point_members())]);
    let (geometry, _) = current_instance(database.pool(), entity, location).await?;
    assert_eq!(geometry.form, written_form(POINT)?);
    assert_eq!(geometry.id(), Some("urn:ngsi-ld:Geometry:2"));
    assert_eq!(geometry.foreign_members(), 0, "the title is dropped");
    assert_eq!(location_bytes(database.pool(), "entity_location", "location", entity).await?, searched);
    assert_eq!(
        location_bytes(database.pool(), "current_attributes", "hoisted_geometry", entity).await?,
        searched
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_hoisted_location_string_holds_its_geometry_in_hoisted_geometry_and_its_location_row_is_kept);
