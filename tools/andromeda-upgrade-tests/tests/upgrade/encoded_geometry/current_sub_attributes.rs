//! A `GeoProperty` sub-attribute written as a JSON string becomes the
//! geometry it encodes in the current state, its row is listed for the
//! broker to key again, and the broker's pass keys it as a write keys the
//! converted tree. A row whose own value is a string as well is rewritten
//! once.

use crate::{
    encoded_geometry::{
        converted::{ReadGeometry, current_instance, current_row, written_form},
        written::{FOOTPRINT, MEMBERED_POINT, MEMBERED_POLYGON, OUTLINE, POINT, POLYGON, POLYGON_ID},
    },
    fixtures::{
        current_state::{insert_encoded_geometry_attribute_beside, insert_entity, insert_number_attribute, intern_attribute},
        rehearsal::at,
        statements::name,
        test_error::UpgradeTestError,
        vocabulary::{encoded_geometry_element, string_element},
    },
};
use andromeda_configuration::schema::database::name_cache::NameCacheConfig;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName};
use andromeda_postgresql_attribute_instance::{name_keys::KeyNames, sub_attribute_keys::stored_tree_keys};
use andromeda_postgresql_context_store::current_attribute::sub_attribute_rekey::{TreeNames, rekey_listed_sub_attributes};
use andromeda_postgresql_name_dictionary::{name_cache::NameCache, schema_epoch::SchemaEpoch};
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType, statement::Statement};
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Order, Query};
use sqlx::PgPool;
use std::sync::Arc;

/// The grains `sub_attribute_rekeys` lists, by Entity.
async fn listed(pool: &PgPool) -> Result<Vec<(i64, i32, String)>, UpgradeTestError> {
    let select = Query::select()
        .columns([name("entity_key"), name("attribute_name_key"), name("dataset_key")])
        .from(name("sub_attribute_rekeys"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as().fetch_all(pool).await?)
}

/// The equality keys the row of `entity_key` stores, as the array literal
/// `sub_eq_keys` holds.
async fn stored_keys(pool: &PgPool, entity_key: i64) -> Result<Option<String>, UpgradeTestError> {
    let select = Query::select()
        .expr(Expr::col(name("sub_eq_keys")).cast_as(name("text")))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .to_owned();
    Ok(select.to_query_scalar::<Option<String>>().fetch_one(pool).await?)
}

/// The Entity holding a plain string beside the geometry string keeps the
/// String key a write computes for it once the pass has keyed it again.
async fn a_string_sub_attribute_becomes_its_geometry_and_its_row_is_keyed_again(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let note = intern_attribute(database.pool(), "https://example.org/note").await?;
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Building:outlined").await?;
    let elements = [encoded_geometry_element(0, outline, MEMBERED_POLYGON), string_element(0, note, "north gate")];
    insert_number_attribute(database.pool(), entity, keys.temperature, 0, &elements).await?;
    let plain = insert_entity(database.pool(), "urn:ngsi-ld:Building:plain").await?;
    insert_number_attribute(database.pool(), plain, keys.temperature, 0, &[string_element(0, note, "north gate")]).await?;

    database.migrate_to_current().await?;

    assert_eq!(listed(database.pool()).await?, [(entity, keys.temperature, String::new())]);
    let mut tree = current_row(database.pool(), entity, keys.temperature).await?.sub_attributes.into_iter();
    let geometry = ReadGeometry::of(tree.next().expect("the outline is the first element").members.value)?;
    assert_eq!(geometry.form, written_form(POLYGON)?);
    assert_eq!(geometry.id(), Some(POLYGON_ID));
    assert!(geometry.bbox().is_some());
    assert_eq!(geometry.foreign_members(), 0, "the title is dropped");

    let epoch = Arc::new(SchemaEpoch::new());
    let attribute_names = NameCache::<AttributeName>::new(database.pool(), &NameCacheConfig::default(), &epoch);
    let entity_type_names = NameCache::<EntityTypeName>::new(database.pool(), &NameCacheConfig::default(), &epoch);
    let dictionaries = TreeNames {
        attribute_names: &attribute_names,
        entity_type_names: &entity_type_names,
    };
    assert_eq!(rekey_listed_sub_attributes(database.pool(), dictionaries).await?, 1);
    assert_eq!(listed(database.pool()).await?, Vec::new());
    let converted = current_row(database.pool(), entity, keys.temperature).await?.sub_attributes;
    let computed = stored_tree_keys(AttributeNameKey::from(keys.temperature), &converted, &KeyNames::default())
        .expect("the keys compute")
        .map(|computed| computed.as_str().to_owned());
    assert!(computed.is_some(), "the plain string is keyed");
    assert_eq!(stored_keys(database.pool(), entity).await?, computed);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_string_sub_attribute_becomes_its_geometry_and_its_row_is_keyed_again);

/// Where the row of `entity_key` stands in its table, as text.
async fn row_place(pool: &PgPool, entity_key: i64) -> Result<String, UpgradeTestError> {
    let select = Query::select()
        .expr(cast(Expr::col(name("ctid")), PostgresType::Text))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .to_owned();
    Ok(select.to_query_scalar::<String>().fetch_one(pool).await?)
}

/// The row is the only one of its table, at the first line pointer of its
/// page, and no other migration rewrites it, so a rewrite moves it to the
/// second, where a second rewrite in the same transaction would move it on
/// to the third.
async fn a_row_whose_value_and_sub_attribute_are_strings_is_rewritten_once_and_listed(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Building:doubly-encoded").await?;
    let elements = [encoded_geometry_element(0, outline, MEMBERED_POINT)];
    insert_encoded_geometry_attribute_beside(database.pool(), entity, footprint, MEMBERED_POLYGON, &elements).await?;
    assert_eq!(row_place(database.pool(), entity).await?, "(0,1)");

    database.migrate_to_current().await?;

    assert_eq!(row_place(database.pool(), entity).await?, "(0,2)");
    assert_eq!(listed(database.pool()).await?, [(entity, footprint, String::new())]);
    let (geometry, tree) = current_instance(database.pool(), entity, footprint).await?;
    assert_eq!(geometry.form, written_form(POLYGON)?);
    assert_eq!(geometry.id(), Some(POLYGON_ID));
    let mut tree = tree.into_iter();
    let outline = ReadGeometry::of(tree.next().expect("the outline is the element").members.value)?;
    assert_eq!(outline.form, written_form(POINT)?);
    assert_eq!(outline.id(), Some("urn:ngsi-ld:Geometry:2"));
    assert!(tree.next().is_none());
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_row_whose_value_and_sub_attribute_are_strings_is_rewritten_once_and_listed);
