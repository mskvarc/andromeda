//! The conversion is no write: it changes no modification time of an
//! instance or an Entity, records no history row, and queues no change, no
//! notification event and no delivery.

use crate::{
    encoded_geometry::written::{FOOTPRINT, MEMBERED_POINT, MEMBERED_POLYGON, OUTLINE},
    fixtures::{
        current_state::{insert_encoded_geometry_attribute, insert_entity, insert_number_attribute, intern_attribute},
        history::{InstanceIdentity, RECORDED_AT, insert_history_row, insert_stream},
        queues::{QueuedChange, encoded_geometry_instance, entity_state_of, insert_notification_event, insert_pending_change},
        rehearsal::at,
        statements::{count_rows, name},
        test_error::UpgradeTestError,
        vocabulary::encoded_geometry_element,
    },
};
use andromeda_postgresql_seaquery::{cast::cast, pg_type::PostgresType, statement::Statement};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::{Expr, Order, Query};
use sqlx::PgPool;
use std::slice;

/// The relations a write adds to: history, and the queues of changes,
/// notification events and deliveries.
const WRITTEN_TO: [&str; 5] = [
    "attribute_history",
    "temporal_append_intents",
    "pending_side_effects",
    "notification_events",
    "notification_deliveries",
];

/// What a write changes and the conversion leaves as it found it.
#[derive(Debug, PartialEq)]
struct Observation {
    /// Each instance's grain beside its `modified_at`, as text.
    instance_times: Vec<(i64, i32, String)>,
    /// Each Entity's key beside its `modified_at`, as text.
    entity_times: Vec<(i64, String)>,
    /// How many rows each relation a write adds to holds.
    row_counts: Vec<(&'static str, i64)>,
}

/// Reads what the conversion must leave unchanged.
async fn observe(pool: &PgPool) -> Result<Observation, UpgradeTestError> {
    let time = || cast(Expr::col(name("modified_at")), PostgresType::Text);
    let instance_times = Query::select()
        .columns([name("entity_key"), name("attribute_name_key")])
        .expr(time())
        .from(name("current_attributes"))
        .order_by(name("entity_key"), Order::Asc)
        .order_by(name("attribute_name_key"), Order::Asc)
        .to_owned()
        .to_query_as::<(i64, i32, String)>()
        .fetch_all(pool)
        .await?;
    let entity_times = Query::select()
        .column(name("entity_key"))
        .expr(time())
        .from(name("entities"))
        .order_by(name("entity_key"), Order::Asc)
        .to_owned()
        .to_query_as::<(i64, String)>()
        .fetch_all(pool)
        .await?;
    let mut row_counts = Vec::new();
    for table in WRITTEN_TO {
        row_counts.push((table, count_rows(pool, table).await?));
    }
    Ok(Observation {
        instance_times,
        entity_times,
        row_counts,
    })
}

async fn the_conversion_changes_no_modification_time_and_records_nothing(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let footprint = intern_attribute(database.pool(), FOOTPRINT).await?;
    let outline = intern_attribute(database.pool(), OUTLINE).await?;
    let entity = insert_entity(database.pool(), "urn:ngsi-ld:Building:untouched").await?;
    insert_encoded_geometry_attribute(database.pool(), entity, footprint, MEMBERED_POLYGON).await?;
    let element = encoded_geometry_element(0, outline, MEMBERED_POINT);
    insert_number_attribute(database.pool(), entity, keys.temperature, 1, slice::from_ref(&element)).await?;
    let stream = insert_stream(database.pool(), entity, keys.temperature).await?;
    insert_history_row(
        database.pool(),
        stream,
        RECORDED_AT,
        &InstanceIdentity::Generated("00000000-0000-4000-8000-0000000000f1"),
        slice::from_ref(&element),
    )
    .await?;
    let state = entity_state_of(
        keys.store,
        &[encoded_geometry_instance(footprint, 0, MEMBERED_POLYGON, slice::from_ref(&element))],
    );
    insert_pending_change(database.pool(), keys.store, &QueuedChange::creating(&state)).await?;
    insert_notification_event(database.pool(), &QueuedChange::creating(&state)).await?;
    let before = observe(database.pool()).await?;

    database.migrate_to_current().await?;

    assert_eq!(observe(database.pool()).await?, before);
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(the_conversion_changes_no_modification_time_and_records_nothing);
