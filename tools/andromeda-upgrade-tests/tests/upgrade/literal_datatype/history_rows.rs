//! A history row whose own datatype and `valueType` are both declared holds
//! the kind its own datatype gives it, and its stream records the shapes its
//! rows then hold.

use crate::{
    fixtures::{
        current_state::{DeclaredScalar, insert_evolving_entity, intern_attribute, intern_type},
        history::{RECORDED_AT, insert_declared_history_row, insert_stream, record_shape},
        rehearsal::at,
        statements::read_documents,
        test_error::UpgradeTestError,
    },
    literal_datatype::held_columns::{held_columns, intern_datatypes},
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::{JsonValueTrait, Value};

/// The bit of a stream's shape mask that records a Property number.
const PROPERTY_NUMBER: usize = 0;

/// The bit that records a Property string.
const PROPERTY_STRING: usize = 1;

/// Whether the shape mask `mask`, as text, has the bit `bit` set.
fn holds(mask: Option<&Value>, bit: usize) -> bool {
    mask.and_then(|mask| mask.as_str())
        .and_then(|bits| bits.as_bytes().get(bit))
        .is_some_and(|bit| *bit == b'1')
}

async fn a_history_row_moves_to_its_own_datatype_and_its_stream_records_the_number(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let keys = intern_datatypes(pool).await?;
    let counter = intern_type(pool, "https://example.org/Counter").await?;
    let count = intern_attribute(pool, "https://example.org/count").await?;
    let entity = insert_evolving_entity(pool, "urn:ngsi-ld:Counter:history", &[counter]).await?;
    let stream = insert_stream(pool, entity, count).await?;
    let held = DeclaredScalar {
        kind: 2,
        number: None,
        string: Some("04"),
        flag: None,
        datatype_key: keys.integer,
        value_type_key: keys.count,
    };
    insert_declared_history_row(pool, stream, RECORDED_AT, &held).await?;
    record_shape(pool, stream, 1).await?;

    database.migrate_to_current().await?;

    assert_eq!(
        held_columns(database.pool(), "attribute_history", "stream_key", stream, "recorded_at").await?,
        [(10, Some("4".to_owned()), None, None)]
    );
    let masks = read_documents(
        database.pool(),
        "temporal_attribute_streams",
        "shape_mask",
        "stream_key",
        Some(("stream_key", stream)),
    )
    .await?;
    let mask = masks.first().cloned().flatten();
    assert!(holds(mask.as_ref(), PROPERTY_NUMBER), "the stream records a number: {mask:?}");
    assert!(!holds(mask.as_ref(), PROPERTY_STRING), "the stream records no string: {mask:?}");
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_history_row_moves_to_its_own_datatype_and_its_stream_records_the_number);
