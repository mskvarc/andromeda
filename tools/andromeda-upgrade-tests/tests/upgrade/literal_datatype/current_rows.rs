//! A top-level Property value whose own datatype and `valueType` are both
//! declared holds the kind its own datatype gives it, and a typed member of a
//! structured value beside a `valueType` the spelling its own datatype
//! commits it in.

use crate::{
    fixtures::{
        current_state::{
            DeclaredScalar,
            insert_declared_object_attribute,
            insert_declared_scalar_attribute,
            insert_entity,
            insert_value_object_attribute,
            intern_attribute,
        },
        rehearsal::at,
        statements::read_documents,
        test_error::UpgradeTestError,
    },
    literal_datatype::held_columns::{BOOLEAN, DECIMAL, DOUBLE, HeldColumns, INTEGER, STRING, held_columns, intern_datatypes},
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::json;

/// A string held for a value its own datatype makes a number, a Boolean or a
/// String, beside each kind of `valueType`, and the columns the upgrade holds
/// it in.
async fn a_stored_scalar_moves_to_the_kind_its_own_datatype_gives_it(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let keys = intern_datatypes(pool).await?;
    let entity = insert_entity(pool, "urn:ngsi-ld:Counter:scalars").await?;
    let scalar = |kind, number, string, flag, datatype_key, value_type_key| DeclaredScalar {
        kind,
        number,
        string,
        flag,
        datatype_key,
        value_type_key,
    };
    let seeded = [
        scalar(2, None, Some("04"), None, keys.integer, keys.count),
        scalar(2, None, Some("4"), None, keys.integer, keys.string),
        scalar(10, Some("0.0000001"), None, None, keys.string, keys.double),
        scalar(10, Some("4"), None, None, keys.string, keys.integer),
        scalar(11, None, None, Some(true), keys.integer, keys.boolean),
        scalar(2, None, Some("1"), None, keys.boolean, keys.count),
        scalar(10, Some("1"), None, None, keys.boolean, keys.integer),
        scalar(10, Some("0.0000001"), None, None, keys.decimal, keys.double),
        scalar(10, Some("4"), None, None, keys.count, keys.integer),
        scalar(2, None, Some("4"), None, keys.count, keys.string),
    ];
    for (ordinal, held) in (0_i32..).zip(&seeded) {
        let attribute = intern_attribute(pool, &format!("https://example.org/scalar{ordinal}")).await?;
        insert_declared_scalar_attribute(pool, entity, attribute, ordinal, held).await?;
    }

    database.migrate_to_current().await?;

    let expected: [HeldColumns; 10] = [
        (10, Some("4".to_owned()), None, None),
        (10, Some("4".to_owned()), None, None),
        (2, None, Some("1E-7".to_owned()), None),
        (2, None, Some("4".to_owned()), None),
        (10, Some("1".to_owned()), None, None),
        (11, None, None, Some(true)),
        (11, None, None, Some(true)),
        (10, Some("0.0000001".to_owned()), None, None),
        (10, Some("4".to_owned()), None, None),
        (2, None, Some("4".to_owned()), None),
    ];
    assert_eq!(
        held_columns(database.pool(), "current_attributes", "entity_key", entity, "ordinal").await?,
        expected
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_stored_scalar_moves_to_the_kind_its_own_datatype_gives_it);

/// XML Schema Definition Language 1.1 Part 2, sections 3.4.13 to 3.4.25: an
/// integer datatype admits neither a fraction nor `INF`, `xsd:unsignedByte`
/// stops at 255 and `xsd:positiveInteger` starts at 1, so the 0 a Boolean
/// `valueType` committed as `false` names no positive integer. `1e200000` is a
/// double's lexical form past what `numeric` holds. Each such value stays in
/// the kind and the columns it was stored in, and 255 under
/// `xsd:unsignedByte` moves.
async fn a_stored_scalar_outside_the_lexical_space_or_range_of_its_own_datatype_stays(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let keys = intern_datatypes(pool).await?;
    let entity = insert_entity(pool, "urn:ngsi-ld:Counter:outside").await?;
    let scalar = |kind, number, string, flag, datatype_key, value_type_key| DeclaredScalar {
        kind,
        number,
        string,
        flag,
        datatype_key,
        value_type_key,
    };
    let seeded = [
        scalar(11, None, None, Some(false), keys.positive_integer, keys.boolean),
        scalar(2, None, Some("300"), None, keys.unsigned_byte, keys.string),
        scalar(2, None, Some("255"), None, keys.unsigned_byte, keys.string),
        scalar(2, None, Some("+INF"), None, keys.integer, keys.string),
        scalar(2, None, Some("5.0"), None, keys.integer, keys.string),
        scalar(2, None, Some("1e200000"), None, keys.double, keys.string),
    ];
    for (ordinal, held) in (0_i32..).zip(&seeded) {
        let attribute = intern_attribute(pool, &format!("https://example.org/outside{ordinal}")).await?;
        insert_declared_scalar_attribute(pool, entity, attribute, ordinal, held).await?;
    }

    database.migrate_to_current().await?;

    let expected: [HeldColumns; 6] = [
        (11, None, None, Some(false)),
        (2, None, Some("300".to_owned()), None),
        (10, Some("255".to_owned()), None, None),
        (2, None, Some("+INF".to_owned()), None),
        (2, None, Some("5.0".to_owned()), None),
        (2, None, Some("1e200000".to_owned()), None),
    ];
    assert_eq!(
        held_columns(database.pool(), "current_attributes", "entity_key", entity, "ordinal").await?,
        expected
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_stored_scalar_outside_the_lexical_space_or_range_of_its_own_datatype_stays);

/// XML Schema Definition Language 1.1 Part 2: a decimal in plain decimal
/// notation, a double in the broker's number spelling, a Boolean as `true`
/// or `false`, and the 1 a Boolean `valueType` committed as `true`. `1E-7`
/// lies outside the `xsd:decimal` lexical space (section 3.3.3), so a member
/// declaring it a decimal keeps it as written.
async fn a_typed_member_beside_a_value_type_takes_the_spelling_of_its_own_datatype(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let keys = intern_datatypes(pool).await?;
    let entity = insert_entity(pool, "urn:ngsi-ld:Counter:members").await?;
    let items = intern_attribute(pool, "https://example.org/items").await?;
    let readings = intern_attribute(pool, "https://example.org/readings").await?;
    let typed = |value: &str, datatype: &str| json!({"@value": value, "@type": datatype});
    let node = json!({"https://example.org/n": [typed("04", INTEGER)]});
    let list = json!([
        typed("04", INTEGER),
        typed("0.0000001", DOUBLE),
        typed("1E-7", DECIMAL),
        typed("true", INTEGER),
        typed("1", BOOLEAN),
        typed("4", STRING),
        "plain",
        {"@list": [typed("007", INTEGER)]},
        node,
    ]);
    insert_declared_object_attribute(pool, entity, items, 0, 7, &list, keys.count).await?;
    insert_declared_object_attribute(pool, entity, readings, 1, 1, &json!([typed("+0.00000010", DECIMAL), 2]), keys.double).await?;

    database.migrate_to_current().await?;

    let respelled = json!([
        typed("4", INTEGER),
        typed("1E-7", DOUBLE),
        typed("1E-7", DECIMAL),
        typed("1", INTEGER),
        typed("true", BOOLEAN),
        typed("4", STRING),
        "plain",
        {"@list": [typed("7", INTEGER)]},
        node,
    ]);
    let several = json!([typed("0.0000001", DECIMAL), 2]);
    assert_eq!(
        read_documents(database.pool(), "current_attributes", "value_object", "ordinal", Some(("entity_key", entity))).await?,
        [Some(respelled), Some(several)]
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_typed_member_beside_a_value_type_takes_the_spelling_of_its_own_datatype);

/// A structured value no `valueType` declares already holds every typed
/// member in the spelling of its own datatype.
async fn a_structured_value_without_a_value_type_is_left_as_it_is(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let entity = insert_entity(pool, "urn:ngsi-ld:Counter:undeclared").await?;
    let items = intern_attribute(pool, "https://example.org/items").await?;
    let value = json!([{"@value": "04", "@type": INTEGER}, 2]);
    insert_value_object_attribute(pool, entity, items, &value).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        read_documents(database.pool(), "current_attributes", "value_object", "ordinal", Some(("entity_key", entity))).await?,
        [Some(value)]
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_structured_value_without_a_value_type_is_left_as_it_is);
