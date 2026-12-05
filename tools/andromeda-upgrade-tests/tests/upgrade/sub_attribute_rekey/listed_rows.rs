//! A row whose sub-attribute holds a JSON literal is listed and keyed again
//! as a write keys it, in the live branch and in a Snapshot's; a row whose
//! tree holds no literal is not listed.

use crate::fixtures::{
    current_state::{insert_entity, insert_number_attribute, intern_attribute},
    rehearsal::at_v1_0_0,
    snapshot_records::insert_v1_0_0_snapshot,
    statements::name,
    test_error::UpgradeTestError,
    vocabulary::string_element,
};
use andromeda_configuration::schema::database::name_cache::NameCacheConfig;
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_ngsi_ld_lexicon::entity_type_name::EntityTypeName;
use andromeda_postgresql_attribute_instance::{
    name_keys::NameKeys,
    sub_attribute::{SubAttributeElement, SubAttributeRecord},
    sub_attribute_keys::sub_attribute_keys,
};
use andromeda_postgresql_context_store::current_attribute::sub_attribute_rekey::rekey_listed_sub_attributes;
use andromeda_postgresql_name_dictionary::name_cache::NameCache;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_stored_values::attribute_name_key::AttributeNameKey;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Order, Query};
use serde_json::{Value, json};
use sqlx::PgPool;

/// The Snapshot whose branch holds a listed row of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:rekeyed";

/// The sub-attribute the literal is held under.
const READING: &str = "https://example.org/reading";

/// A Property element under `attribute_key` holding the JSON literal 5.
fn literal_element(attribute_key: i32) -> Value {
    json!({
        "parent": 0,
        "attribute_name_key": attribute_key,
        "attribute_kind": 1,
        "value_kind": 5,
        "value_object": {"@value": 5, "@type": "@json"}
    })
}

/// The grains `sub_attribute_rekeys` lists in the branch `pool` resolves to.
async fn listed(pool: &PgPool) -> Result<Vec<(i64, i32, String)>, UpgradeTestError> {
    let select = Query::select()
        .columns([name("entity_key"), name("attribute_name_key"), name("dataset_key")])
        .from(name("sub_attribute_rekeys"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_as().fetch_all(pool).await?)
}

/// The keys the row of `entity_key` stores, and the keys a write computes for
/// the tree it holds, both as the array literal `sub_eq_keys` holds.
async fn stored_and_computed(pool: &PgPool, entity_key: i64, attribute_key: i32) -> Result<(Option<String>, Option<String>), UpgradeTestError> {
    let select = Query::select()
        .expr(Expr::col(name("sub_eq_keys")).cast_as(name("text")))
        .column(name("sub_attributes"))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .to_owned();
    let (stored, tree): (Option<String>, Option<Vec<SubAttributeRecord>>) = select.to_query_as().fetch_one(pool).await?;
    let elements = tree
        .unwrap_or_default()
        .into_iter()
        .map(SubAttributeElement::try_from)
        .collect::<Result<Vec<_>, _>>()?;
    let computed = sub_attribute_keys(AttributeNameKey::from(attribute_key), &elements, &NameKeys::default())
        .expect("the keys compute")
        .map(|keys| keys.as_str().to_owned());
    Ok((stored, computed))
}

#[tokio::test]
async fn a_row_holding_a_json_literal_is_listed_and_keyed_again_in_the_live_branch_and_a_snapshot() -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at_v1_0_0().await?;
    let reading = intern_attribute(database.pool(), READING).await?;
    let literal = insert_entity(database.pool(), "urn:ngsi-ld:Sensor:literal").await?;
    insert_number_attribute(database.pool(), literal, keys.temperature, 0, &[literal_element(reading)]).await?;
    let plain = insert_entity(database.pool(), "urn:ngsi-ld:Sensor:plain").await?;
    insert_number_attribute(database.pool(), plain, keys.temperature, 0, &[string_element(0, reading, "5")]).await?;
    let snapshot = insert_v1_0_0_snapshot(&database, SNAPSHOT, SnapshotBranch::Published).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = insert_entity(&branch, "urn:ngsi-ld:Sensor:literal").await?;
    insert_number_attribute(&branch, captured, keys.temperature, 0, &[literal_element(reading)]).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_eq!(listed(database.pool()).await?, vec![(literal, keys.temperature, String::new())]);
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_eq!(listed(&branch).await?, vec![(captured, keys.temperature, String::new())]);
    let (stale, computed) = stored_and_computed(database.pool(), literal, keys.temperature).await?;
    assert!(computed.is_some(), "a JSON literal holding 5 has the key of the number 5");
    assert_ne!(stale, computed, "v1.0.0 stored no key for the literal");

    let entity_type_names = NameCache::<EntityTypeName>::new(database.pool(), &NameCacheConfig::default());
    assert_eq!(rekey_listed_sub_attributes(database.pool(), &entity_type_names).await?, 2);

    for (pool, entity_key) in [(database.pool(), literal), (&branch, captured)] {
        let (stored, computed) = stored_and_computed(pool, entity_key, keys.temperature).await?;
        assert_eq!(stored, computed, "entity {entity_key}");
        assert_eq!(listed(pool).await?, Vec::new());
    }
    let (stored, computed) = stored_and_computed(database.pool(), plain, keys.temperature).await?;
    assert_eq!(stored, None, "the unlisted row keeps what v1.0.0 stored");
    assert!(computed.is_some());
    branch.close().await;
    assert_eq!(rekey_listed_sub_attributes(database.pool(), &entity_type_names).await?, 0);
    database.drop_database().await?;
    Ok(())
}
