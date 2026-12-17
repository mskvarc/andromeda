//! A row whose sub-attribute holds a JSON literal is listed and keyed again
//! as a write keys it, in the live branch and in a Snapshot's; a row whose
//! tree holds no literal is not listed.

use crate::fixtures::{
    current_state::{insert_entity, insert_number_attribute, intern_attribute, intern_type},
    rehearsal::at,
    snapshot_records::insert_snapshot,
    statements::{bigints, name},
    test_error::UpgradeTestError,
    vocabulary::string_element,
};
use andromeda_configuration::schema::database::name_cache::NameCacheConfig;
use andromeda_context_space::snapshot_branch::SnapshotBranch;
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, reference::NgsiLdReference};
use andromeda_postgresql_attribute_instance::{
    name_keys::KeyNames,
    sub_attribute::{SubAttributeElement, SubAttributeRecord},
    sub_attribute_keys::stored_tree_keys,
};
use andromeda_postgresql_context_store::current_attribute::sub_attribute_rekey::{TreeNames, rekey_listed_sub_attributes};
use andromeda_postgresql_name_dictionary::{name_cache::NameCache, name_lookup::NameLookup, schema_epoch::SchemaEpoch};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_stored_values::{
    attribute_name_key::AttributeNameKey,
    entity_type_name_key::EntityTypeNameKey,
    sub_attribute_key::{
        key::{KeyedValue, SubAttributeKey, TextKind},
        path_hash::PathHash,
    },
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use bigdecimal::BigDecimal;
use pretty_assertions::assert_eq;
use sea_query::{Expr, ExprTrait, Order, Query};
use sonic_rs::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

/// The Snapshot whose branch holds a listed row of its own.
const SNAPSHOT: &str = "urn:ngsi-ld:Snapshot:rekeyed";

/// The sub-attribute the literal is held under.
const READING: &str = "https://example.org/reading";

/// The `valueType` declaring the members of the array element.
const INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";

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

/// A Property element under `attribute_key` holding an array of the JSON
/// literal `"4"` and the number 7, its members declared by the `valueType`
/// key `value_type_key`.
fn declared_array_element(attribute_key: i32, value_type_key: i32) -> Value {
    json!({
        "parent": 0,
        "attribute_name_key": attribute_key,
        "attribute_kind": 1,
        "value_kind": 5,
        "value_object": [{"@value": "4", "@type": "@json"}, 7],
        "value_type_key": value_type_key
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

/// The names of the attribute keys `attributes` and of the `valueType` keys
/// `types`, read from the dictionaries as the broker reads them.
async fn tree_names(pool: &PgPool, attributes: &[i32], types: &[i32]) -> Result<KeyNames, UpgradeTestError> {
    let attributes: Vec<AttributeNameKey> = attributes.iter().copied().map(AttributeNameKey::from).collect();
    let types: Vec<EntityTypeNameKey> = types.iter().copied().map(EntityTypeNameKey::from).collect();
    let epoch = Arc::new(SchemaEpoch::new());
    let attribute_names = NameCache::<AttributeName>::new(pool, &NameCacheConfig::default(), &epoch)
        .names_of(&attributes)
        .await?;
    let type_names = NameCache::<EntityTypeName>::new(pool, &NameCacheConfig::default(), &epoch)
        .names_of(&types)
        .await?;
    Ok(KeyNames::from_pairs(
        attribute_names,
        type_names.into_iter().map(|(key, name)| (key, NgsiLdReference::from(&name))),
    ))
}

/// The keys the row of `entity_key` stores, and the keys this build computes
/// for the tree it holds, its keys named by `names`, both as the array literal
/// `sub_eq_keys` holds.
async fn stored_and_computed(
    pool: &PgPool,
    entity_key: i64,
    attribute_key: i32,
    names: &KeyNames,
) -> Result<(Option<String>, Option<String>), UpgradeTestError> {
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
    let computed = stored_tree_keys(AttributeNameKey::from(attribute_key), &elements, names)
        .expect("the keys compute")
        .map(|keys| keys.as_str().to_owned());
    Ok((stored, computed))
}

/// The keys the row of `entity_key` stores.
async fn stored_keys(pool: &PgPool, entity_key: i64) -> Result<Vec<i64>, UpgradeTestError> {
    let select = Query::select()
        .column(name("sub_eq_keys"))
        .from(name("current_attributes"))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .to_owned();
    let (keys,): (Option<Vec<i64>>,) = select.to_query_as().fetch_one(pool).await?;
    Ok(keys.unwrap_or_default())
}

/// Store `keys` as the equality keys of the row of `entity_key`.
async fn store_keys(pool: &PgPool, entity_key: i64, keys: &[i64]) -> Result<(), UpgradeTestError> {
    let update = Query::update()
        .table(name("current_attributes"))
        .value(name("sub_eq_keys"), bigints(keys))
        .and_where(Expr::col(name("entity_key")).eq(entity_key))
        .to_owned();
    update.to_query().execute(pool).await?;
    Ok(())
}

async fn a_row_holding_a_json_literal_is_listed_and_keyed_again_in_the_live_branch_and_a_snapshot(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let reading = intern_attribute(database.pool(), READING).await?;
    let integer = intern_type(database.pool(), INTEGER).await?;
    let literal = insert_entity(database.pool(), "urn:ngsi-ld:Sensor:literal").await?;
    insert_number_attribute(database.pool(), literal, keys.temperature, 0, &[literal_element(reading)]).await?;
    let declared = insert_entity(database.pool(), "urn:ngsi-ld:Sensor:declared").await?;
    insert_number_attribute(database.pool(), declared, keys.temperature, 0, &[declared_array_element(reading, integer)]).await?;
    // Every sealed release read a string member under an XSD number
    // `valueType` as that number, the JSON literal "4" among them.
    let path = PathHash::ROOT
        .child(AttributeNameKey::from(keys.temperature))
        .child(AttributeNameKey::from(reading));
    let number = |value: i32| SubAttributeKey::of(path, KeyedValue::Number(&BigDecimal::from(value))).get();
    let string_four = SubAttributeKey::of(path, KeyedValue::Text("4", TextKind::String)).get();
    store_keys(database.pool(), declared, &[number(4), number(7)]).await?;
    let plain = insert_entity(database.pool(), "urn:ngsi-ld:Sensor:plain").await?;
    insert_number_attribute(database.pool(), plain, keys.temperature, 0, &[string_element(0, reading, "5")]).await?;
    let snapshot = insert_snapshot(&database, SNAPSHOT, SnapshotBranch::Published, release).await?;
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    let captured = insert_entity(&branch, "urn:ngsi-ld:Sensor:literal").await?;
    insert_number_attribute(&branch, captured, keys.temperature, 0, &[literal_element(reading)]).await?;
    branch.close().await;

    database.migrate_to_current().await?;

    assert_eq!(
        listed(database.pool()).await?,
        vec![(literal, keys.temperature, String::new()), (declared, keys.temperature, String::new())]
    );
    assert_eq!(stored_keys(database.pool(), declared).await?, vec![number(4), number(7)]);
    let branch = database.branch_pool(snapshot, SnapshotBranch::Published).await?;
    assert_eq!(listed(&branch).await?, vec![(captured, keys.temperature, String::new())]);
    let names = tree_names(database.pool(), &[reading], &[integer]).await?;
    let (stale, computed) = stored_and_computed(database.pool(), literal, keys.temperature, &names).await?;
    assert!(computed.is_some(), "a JSON literal holding 5 has the key of the number 5");
    assert_ne!(stale, computed, "the sealed release stored no key for the literal");
    let (stale, computed) = stored_and_computed(database.pool(), declared, keys.temperature, &names).await?;
    assert_ne!(stale, computed, "the sealed release keyed the literal \"4\" as the number 4");

    let epoch = Arc::new(SchemaEpoch::new());
    let attribute_names = NameCache::<AttributeName>::new(database.pool(), &NameCacheConfig::default(), &epoch);
    let entity_type_names = NameCache::<EntityTypeName>::new(database.pool(), &NameCacheConfig::default(), &epoch);
    let dictionaries = TreeNames {
        attribute_names: &attribute_names,
        entity_type_names: &entity_type_names,
    };
    assert_eq!(rekey_listed_sub_attributes(database.pool(), dictionaries).await?, 3);

    for (pool, entity_key) in [(database.pool(), literal), (database.pool(), declared), (&branch, captured)] {
        let (stored, computed) = stored_and_computed(pool, entity_key, keys.temperature, &names).await?;
        assert_eq!(stored, computed, "entity {entity_key}");
        assert_eq!(listed(pool).await?, Vec::new());
    }
    let rekeyed = stored_keys(database.pool(), declared).await?;
    assert!(rekeyed.contains(&string_four), "the literal \"4\" is keyed as the String it holds: {rekeyed:?}");
    assert!(rekeyed.contains(&number(7)), "the member 7 keeps the key of the number 7: {rekeyed:?}");
    assert!(!rekeyed.contains(&number(4)), "no member is the number 4: {rekeyed:?}");
    let (stored, computed) = stored_and_computed(database.pool(), plain, keys.temperature, &names).await?;
    assert_eq!(stored, None, "the unlisted row keeps what the sealed release stored");
    assert!(computed.is_some());
    branch.close().await;
    assert_eq!(rekey_listed_sub_attributes(database.pool(), dictionaries).await?, 0);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_1!(a_row_holding_a_json_literal_is_listed_and_keyed_again_in_the_live_branch_and_a_snapshot);
