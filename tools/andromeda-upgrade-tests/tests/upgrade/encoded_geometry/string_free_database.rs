//! A database that holds no `GeoProperty` value written as a JSON string
//! upgrades with no row of the current state, history or a queue rewritten,
//! though it holds geometries and strings of other families, a String
//! Property whose text encodes a geometry among them, and lists no row to be
//! keyed again.

use crate::{
    encoded_geometry::written::{FOOTPRINT, OUTLINE},
    fixtures::{
        current_state::{insert_entity, insert_geometry_attribute, insert_number_attribute, insert_string_attribute, intern_attribute},
        history::{InstanceIdentity, RECORDED_AT, insert_history_row, insert_stream},
        queues::{QueuedChange, entity_state, insert_append_intent, insert_notification_event, insert_pending_change, temporal_entry},
        rehearsal::at,
        statements::{count_rows, read_row_versions},
        test_error::UpgradeTestError,
        vocabulary::{geometry_element, string_element},
    },
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sqlx::PgPool;

/// The relations that hold instances.
const HOLDERS: [&str; 5] = [
    "current_attributes",
    "attribute_history",
    "pending_side_effects",
    "notification_events",
    "temporal_append_intents",
];

/// The row versions of each relation that holds instances.
async fn row_versions(pool: &PgPool) -> Result<Vec<(&'static str, Vec<String>)>, UpgradeTestError> {
    let mut versions = Vec::new();
    for holder in HOLDERS {
        versions.push((holder, read_row_versions(pool, holder).await?));
    }
    Ok(versions)
}

/// A row's `xmin` names the transaction that wrote its current version, so an
/// update of the row replaces it. The geometry is no default `location`,
/// whose row the upgrade marks and moves.
async fn a_database_holding_no_geometry_string_upgrades_with_no_row_rewritten(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let note = intern_attribute(database.pool(), "https://example.org/note").await?;
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Building:plain").await?;
    insert_geometry_attribute(database.pool(), entity, footprint, "", "POLYGON((0 0,1 0,1 1,0 0))").await?;
    let elements = [
        geometry_element(0, outline, "SRID=4326;POINT(1 2)"),
        string_element(0, note, r#"{"type":"Point","coordinates":[1,2]}"#),
    ];
    insert_number_attribute(database.pool(), entity, keys.temperature, 1, &elements).await?;
    insert_string_attribute(database.pool(), entity, note, 2, r#"{"type":"Point","coordinates":[1,2]}"#).await?;
    let stream = insert_stream(database.pool(), entity, keys.temperature).await?;
    insert_history_row(
        database.pool(),
        stream,
        RECORDED_AT,
        &InstanceIdentity::Generated("00000000-0000-4000-8000-0000000000f1"),
        &elements,
    )
    .await?;
    let state = entity_state(keys.store, keys.temperature, &elements);
    insert_pending_change(database.pool(), keys.store, &QueuedChange::creating(&state)).await?;
    insert_notification_event(database.pool(), &QueuedChange::creating(&state)).await?;
    insert_append_intent(database.pool(), keys.store, &[temporal_entry(keys.temperature, &elements)]).await?;
    let before = row_versions(database.pool()).await?;

    database.migrate_to_current().await?;

    assert_eq!(row_versions(database.pool()).await?, before);
    assert_eq!(count_rows(database.pool(), "sub_attribute_rekeys").await?, 0);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_database_holding_no_geometry_string_upgrades_with_no_row_rewritten);
