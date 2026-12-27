//! A top-level `GeoProperty` instance written as a JSON string becomes the
//! geometry it encodes, held as a write holds it: its positions as a write
//! encodes them, its `bbox` and `id` beside them and no other member, its
//! repaired form where it is invalid, its great-circle reach where a write
//! stores one, and no text.

use crate::{
    encoded_geometry::{
        converted::{ConvertedColumns, GeometryColumns, converted_columns, current_instance, written_form, written_reach},
        written::{FOOTPRINT, LINE, MEMBERED_POLYGON, POLYGON, POLYGON_BBOX, POLYGON_ID, long_line, polygon_members},
    },
    fixtures::{
        current_state::{STRING_BOUND, insert_encoded_geometry_attribute, insert_entity, intern_attribute},
        rehearsal::at,
        statements::{name, read_documents},
        test_error::UpgradeTestError,
    },
};
use andromeda_ngsi_ld_geometry::bounding_box::BoundingBox;
use andromeda_postgresql_seaquery::{
    postgis::{st_as_ewkb, st_make_valid},
    statement::Statement,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Query};
use sqlx::PgPool;

/// A Polygon whose ring crosses itself, a bow-tie.
const BOW_TIE: &str = r#"{"type":"Polygon","coordinates":[[[0,0],[2,2],[2,0],[0,2],[0,0]]]}"#;

/// A `LineString` each of whose positions carries an altitude.
const ELEVATED_LINE: &str = r#"{"type":"LineString","coordinates":[[1,2,3],[4,5,6]]}"#;

/// A `LineString` whose altitudes are integers past the 64-bit range, beside
/// a fraction and an exponent.
const FAR_ALTITUDE_LINE: &str = r#"{"type":"LineString","coordinates":[[1,2,100000000000000000000000000],[3.5,-4e1,-100000000000000000000000000]]}"#;

/// The positions every release read [`FAR_ALTITUDE_LINE`] as, each number
/// the double nearest it.
const FAR_ALTITUDE_POSITIONS: &str = r#"{"type":"LineString","coordinates":[[1,2,1e26],[3.5,-40,-1e26]]}"#;

/// The columns of a converted instance row that is not hoisted and holds the
/// positions the JSON text `positions` encodes, beside the repaired form
/// `valid`: a reach exactly where the broker's own write stores one for those
/// positions.
fn converted_instance_row(positions: &str, valid: Option<Vec<u8>>) -> Result<ConvertedColumns, UpgradeTestError> {
    Ok(ConvertedColumns {
        value_kind: 4,
        holds_text: false,
        geometry_columns: GeometryColumns::ValueGeometry,
        valid,
        stores_reach: written_reach(positions)?.is_some(),
    })
}

/// An Entity of its own holding the default instance of the footprint written
/// as `text`, and the attribute key of the footprint.
async fn seed(pool: &PgPool, id: &str, text: &str) -> Result<(i64, i32), UpgradeTestError> {
    let footprint = intern_attribute(pool, FOOTPRINT).await?;
    let entity = insert_entity(pool, id).await?;
    insert_encoded_geometry_attribute(pool, entity, footprint, text).await?;
    Ok((entity, footprint))
}

async fn a_top_level_string_becomes_its_geometry_with_its_bbox_and_id_and_no_other_member(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let (entity, footprint) = seed(database.pool(), "urn:ngsi-ld:Building:polygon", MEMBERED_POLYGON).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        converted_columns(database.pool(), entity, footprint).await?,
        converted_instance_row(POLYGON, None)?
    );
    let members = read_documents(database.pool(), "current_attributes", "value_geometry_members", "entity_key", None).await?;
    assert_eq!(members, [Some(polygon_members())]);
    let (geometry, sub_attributes) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(POLYGON)?);
    assert_eq!(
        geometry.bbox(),
        Some(&BoundingBox::try_from_ordinates(&POLYGON_BBOX).expect("the polygon's bbox is one"))
    );
    assert_eq!(geometry.id(), Some(POLYGON_ID));
    assert_eq!(geometry.foreign_members(), 0, "the title is dropped");
    assert_eq!(sub_attributes, Vec::new());
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_top_level_string_becomes_its_geometry_with_its_bbox_and_id_and_no_other_member);

async fn a_string_held_past_the_bound_of_value_string_becomes_its_geometry(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let text = long_line();
    assert!(text.len() > STRING_BOUND, "the text sits in value_long_text");
    let (mut database, _) = at(release).await?;
    let (entity, footprint) = seed(database.pool(), "urn:ngsi-ld:Building:long", &text).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        converted_columns(database.pool(), entity, footprint).await?,
        converted_instance_row(LINE, None)?
    );
    let (geometry, _) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(LINE)?);
    assert!(geometry.members.is_none(), "the note is dropped: {:?}", geometry.members);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_string_held_past_the_bound_of_value_string_becomes_its_geometry);

/// The repaired form a write stores is `ST_MakeValid` of the written
/// geometry, which the server computes here from the geometry the row holds.
async fn a_self_intersecting_polygon_holds_its_repaired_form_beside_it(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let (entity, footprint) = seed(database.pool(), "urn:ngsi-ld:Building:bow-tie", BOW_TIE).await?;

    database.migrate_to_current().await?;

    let repaired = Query::select()
        .expr(st_as_ewkb(st_make_valid(Expr::col(name("value_geometry")))))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity))
        .to_owned()
        .to_query_scalar::<Vec<u8>>()
        .fetch_one(database.pool())
        .await?;
    assert_eq!(
        converted_columns(database.pool(), entity, footprint).await?,
        converted_instance_row(BOW_TIE, Some(repaired))?
    );
    let (geometry, _) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(BOW_TIE)?, "the written ring is kept as written");
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_self_intersecting_polygon_holds_its_repaired_form_beside_it);

async fn an_elevated_line_keeps_the_altitude_of_every_position(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let (entity, footprint) = seed(database.pool(), "urn:ngsi-ld:Building:elevated", ELEVATED_LINE).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        converted_columns(database.pool(), entity, footprint).await?,
        converted_instance_row(ELEVATED_LINE, None)?
    );
    let (geometry, _) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(ELEVATED_LINE)?);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(an_elevated_line_keeps_the_altitude_of_every_position);

async fn an_integer_altitude_past_the_64_bit_range_converts_to_the_double_nearest_it(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let (entity, footprint) = seed(database.pool(), "urn:ngsi-ld:Building:far-altitude", FAR_ALTITUDE_LINE).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        converted_columns(database.pool(), entity, footprint).await?,
        converted_instance_row(FAR_ALTITUDE_POSITIONS, None)?
    );
    let (geometry, _) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(FAR_ALTITUDE_POSITIONS)?);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(an_integer_altitude_past_the_64_bit_range_converts_to_the_double_nearest_it);

#[test]
fn a_write_reads_the_far_altitudes_as_the_doubles_nearest_them() -> Result<(), UpgradeTestError> {
    assert_eq!(written_form(FAR_ALTITUDE_LINE)?, written_form(FAR_ALTITUDE_POSITIONS)?);
    Ok(())
}
