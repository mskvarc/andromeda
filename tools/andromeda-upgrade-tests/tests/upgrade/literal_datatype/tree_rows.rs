//! A sub-attribute value whose own datatype and `valueType` are both declared
//! holds the kind its own datatype gives it, a typed member of its structured
//! value the spelling its own datatype commits it in, and the row is listed
//! for its equality keys to be written again; a row whose tree holds no such
//! value is not listed.

use crate::{
    fixtures::{
        current_state::{insert_entity, insert_number_attribute, intern_attribute},
        rehearsal::at,
        statements::{name, read_documents},
        test_error::UpgradeTestError,
    },
    literal_datatype::held_columns::{DECIMAL, intern_datatypes},
};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Order, Query};
use sonic_rs::{Value, json};
use sqlx::PgPool;

/// The entity keys `sub_attribute_rekeys` lists.
async fn listed_entities(pool: &PgPool) -> Result<Vec<i64>, UpgradeTestError> {
    let select = Query::select()
        .column(name("entity_key"))
        .from(name("sub_attribute_rekeys"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned();
    Ok(select.to_query_scalar().fetch_all(pool).await?)
}

/// The fields of the element `element` the upgrade may change.
fn held_fields(element: &Value) -> Value {
    json!({
        "value_kind": element["value_kind"],
        "value_number": element["value_number"],
        "value_string": element["value_string"],
        "value_object": element["value_object"],
    })
}

async fn a_sub_attribute_value_moves_to_its_own_datatype_and_its_row_is_listed(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let keys = intern_datatypes(pool).await?;
    let count = intern_attribute(pool, "https://example.org/count").await?;
    let reading = intern_attribute(pool, "https://example.org/reading").await?;
    let declared = insert_entity(pool, "urn:ngsi-ld:Counter:tree").await?;
    let plain = insert_entity(pool, "urn:ngsi-ld:Counter:plain-tree").await?;
    let scalar = json!({
        "parent": 0,
        "attribute_name_key": reading,
        "attribute_kind": 1,
        "value_kind": 2,
        "value_string": "04",
        "value_datatype_key": keys.integer,
        "value_type_key": keys.count
    });
    let structured = json!({
        "parent": 0,
        "attribute_name_key": reading,
        "dataset_id": "urn:ngsi-ld:Dataset:several",
        "attribute_kind": 1,
        "value_kind": 5,
        "value_object": [{"@value": "+0.00000010", "@type": DECIMAL}, 2],
        "value_type_key": keys.double
    });
    // A lexical form of `xsd:double` past what `numeric` holds stays a string.
    // A sub-attribute is converted by a function that reads each element with
    // its own values, so the cast of this text is never folded into a plan.
    let overflowing = json!({
        "parent": 0,
        "attribute_name_key": reading,
        "dataset_id": "urn:ngsi-ld:Dataset:overflowing",
        "attribute_kind": 1,
        "value_kind": 2,
        "value_string": "1e200000",
        "value_datatype_key": keys.double,
        "value_type_key": keys.string
    });
    let undeclared = json!({
        "parent": 0,
        "attribute_name_key": reading,
        "attribute_kind": 1,
        "value_kind": 2,
        "value_string": "04"
    });
    insert_number_attribute(pool, declared, count, 0, &[scalar, structured, overflowing]).await?;
    insert_number_attribute(pool, plain, count, 0, &[undeclared]).await?;

    database.migrate_to_current().await?;

    let trees = read_documents(
        database.pool(),
        "current_attributes",
        "sub_attributes",
        "entity_key",
        Some(("entity_key", declared)),
    )
    .await?;
    let elements = trees.first().cloned().flatten().expect("the tree is held");
    assert_eq!(
        [held_fields(&elements[0]), held_fields(&elements[1]), held_fields(&elements[2])],
        [
            json!({"value_kind": 10, "value_number": 4, "value_string": null, "value_object": null}),
            json!({
                "value_kind": 5,
                "value_number": null,
                "value_string": null,
                "value_object": [{"@value": "0.0000001", "@type": DECIMAL}, 2]
            }),
            json!({"value_kind": 2, "value_number": null, "value_string": "1e200000", "value_object": null}),
        ]
    );
    assert_eq!(listed_entities(database.pool()).await?, [declared]);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_sub_attribute_value_moves_to_its_own_datatype_and_its_row_is_listed);
