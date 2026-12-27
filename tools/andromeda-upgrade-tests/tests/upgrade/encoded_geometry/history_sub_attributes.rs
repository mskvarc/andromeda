//! A `GeoProperty` sub-attribute written as a JSON string becomes the
//! geometry it encodes in every history row, in a chunk the columnstore holds
//! and in one the rowstore holds, however few rows the server lets one
//! statement decompress.

use crate::{
    encoded_geometry::{
        converted::{ReadGeometry, written_form},
        written::{MEMBERED_POLYGON, OUTLINE, POLYGON, POLYGON_ID},
    },
    fixtures::{
        columnstore::{bound_decompression, convert_history_to_columnstore, history_chunks_in_columnstore},
        current_state::{insert_entity, intern_attribute},
        history::{InstanceIdentity, RECORDED_AT, insert_history_row, insert_stream},
        rehearsal::at,
        statements::name,
        test_error::UpgradeTestError,
        vocabulary::encoded_geometry_element,
    },
};
use andromeda_postgresql_attribute_instance::sub_attribute::SubAttributeRecord;
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Order, Query};
use std::slice;

/// The instances of the history rows the columnstore holds. One converted
/// batch holds all three, more than the one row the bound lets a statement
/// decompress.
const COLUMNSTORE_INSTANCES: [&str; 3] = [
    "00000000-0000-4000-8000-0000000000f1",
    "00000000-0000-4000-8000-0000000000f2",
    "00000000-0000-4000-8000-0000000000f3",
];

/// The instance of the history row recorded after the columnstore took the
/// first chunk.
const ROWSTORE_INSTANCE: &str = "00000000-0000-4000-8000-0000000000f4";

/// A write clock five weeks past [`RECORDED_AT`], in a chunk of its own.
const RECORDED_LATER: &str = "2025-03-03T21:00:00Z";

async fn a_string_sub_attribute_becomes_its_geometry_in_history_the_columnstore_and_the_rowstore_hold(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Building:recorded").await?;
    let stream = insert_stream(database.pool(), entity, keys.temperature).await?;
    let element = encoded_geometry_element(0, outline, MEMBERED_POLYGON);
    for instance in COLUMNSTORE_INSTANCES {
        insert_history_row(
            database.pool(),
            stream,
            RECORDED_AT,
            &InstanceIdentity::Generated(instance),
            slice::from_ref(&element),
        )
        .await?;
    }
    convert_history_to_columnstore(database.pool()).await?;
    insert_history_row(
        database.pool(),
        stream,
        RECORDED_LATER,
        &InstanceIdentity::Generated(ROWSTORE_INSTANCE),
        slice::from_ref(&element),
    )
    .await?;
    assert_eq!(history_chunks_in_columnstore(database.pool()).await?, [true, false]);
    bound_decompression(database.pool(), 1).await?;

    database.migrate_to_current().await?;

    let trees = Query::select()
        .column(name("sub_attributes"))
        .from(name("attribute_history"))
        .order_by(name("recorded_at"), Order::Asc)
        .to_owned()
        .to_query_scalar::<Option<Vec<SubAttributeRecord>>>()
        .fetch_all(database.pool())
        .await?;
    assert_eq!(trees.len(), COLUMNSTORE_INSTANCES.len() + 1);
    for tree in trees {
        let mut elements = tree.unwrap_or_default().into_iter();
        let geometry = ReadGeometry::of_element(elements.next().expect("the outline is the element"))?;
        assert_eq!(geometry.form, written_form(POLYGON)?);
        assert_eq!(geometry.id(), Some(POLYGON_ID));
        assert!(geometry.bbox().is_some());
        assert_eq!(geometry.foreign_members(), 0, "the title is dropped");
        assert!(elements.next().is_none());
    }
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_string_sub_attribute_becomes_its_geometry_in_history_the_columnstore_and_the_rowstore_hold);
