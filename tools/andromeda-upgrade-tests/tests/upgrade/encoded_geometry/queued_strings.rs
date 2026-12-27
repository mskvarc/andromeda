//! A `GeoProperty` value written as a JSON string becomes the geometry it
//! encodes in each queue: among the sub-attributes of an append intent entry,
//! and as a top-level instance and a sub-attribute in both states of a
//! pending change and of a notification event, a long text included.

use crate::{
    encoded_geometry::{
        converted::{ReadGeometry, queued_instance, written_form},
        written::{FOOTPRINT, LINE, MEMBERED_POINT, MEMBERED_POLYGON, OUTLINE, POINT, POLYGON, long_line},
    },
    fixtures::{
        current_state::intern_attribute,
        queues::{
            ChangedInstance,
            QueuedChange,
            encoded_geometry_instance,
            entity_state_of,
            insert_append_intent,
            insert_notification_event,
            insert_pending_change,
            temporal_entry,
        },
        rehearsal::{Keys, at},
        statements::name,
        test_error::UpgradeTestError,
        vocabulary::encoded_geometry_element,
    },
};
use andromeda_postgresql_context_store::{entity_state_record::state_record::EntityStateRecord, pending_side_effects::change_event_record::PendingChangeEvent};
use andromeda_postgresql_seaquery::statement::Statement;
use andromeda_postgresql_temporal_store::temporal_entry_record::TemporalEntryRecord;
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sea_query::Query;
use sonic_rs::Value;
use sqlx::PgPool;

/// The keys of the two attributes the strings are written under.
#[derive(Debug, Clone, Copy)]
struct Attributes {
    /// The top-level `GeoProperty`.
    footprint: i32,
    /// The `GeoProperty` sub-attribute.
    outline: i32,
}

/// Adds the two attributes to the dictionary.
async fn intern(pool: &PgPool) -> Result<Attributes, UpgradeTestError> {
    Ok(Attributes {
        footprint: intern_attribute(pool, FOOTPRINT).await?,
        outline: intern_attribute(pool, OUTLINE).await?,
    })
}

/// The state after a change: the footprint written as the Polygon string,
/// whose outline is the Point string.
fn state_after(keys: Keys, attributes: Attributes) -> Value {
    let outline = [encoded_geometry_element(0, attributes.outline, MEMBERED_POINT)];
    entity_state_of(keys.store, &[encoded_geometry_instance(attributes.footprint, 0, MEMBERED_POLYGON, &outline)])
}

/// The state before a change: the footprint written as a string past the
/// bound of `value_string`.
fn state_before(keys: Keys, attributes: Attributes) -> Value {
    entity_state_of(keys.store, &[encoded_geometry_instance(attributes.footprint, 0, &long_line(), &[])])
}

/// Holds the queued state `state` to [`state_after`] once converted.
fn assert_converted_after(state: EntityStateRecord) -> Result<(), UpgradeTestError> {
    let mut instances = state.instances.into_iter();
    let (geometry, outline) = queued_instance(instances.next().expect("the footprint is queued"))?;
    assert_eq!(geometry.form, written_form(POLYGON)?);
    assert_eq!(geometry.id(), Some("urn:ngsi-ld:Geometry:1"));
    assert!(geometry.bbox().is_some());
    assert_eq!(geometry.foreign_members(), 0);
    let mut outline = outline.into_iter();
    let element = ReadGeometry::of(outline.next().expect("the outline is queued").members.value)?;
    assert_eq!(element.form, written_form(POINT)?);
    assert_eq!(element.id(), Some("urn:ngsi-ld:Geometry:2"));
    assert!(instances.next().is_none());
    Ok(())
}

/// Holds the queued state `state` to [`state_before`] once converted.
fn assert_converted_before(state: EntityStateRecord) -> Result<(), UpgradeTestError> {
    let mut instances = state.instances.into_iter();
    let (geometry, outline) = queued_instance(instances.next().expect("the footprint is queued"))?;
    assert_eq!(geometry.form, written_form(LINE)?);
    assert!(geometry.members.is_none(), "the note is dropped");
    assert_eq!(outline, Vec::new());
    Ok(())
}

/// The change from [`state_before`] to [`state_after`], which updated the
/// footprint.
fn update<'a>(state: &'a Value, previous: &'a Value, touched: &'a [ChangedInstance<'a>]) -> QueuedChange<'a> {
    QueuedChange {
        lifecycle: 2,
        previous: Some(previous),
        instances: touched,
        ..QueuedChange::creating(state)
    }
}

async fn a_string_among_the_sub_attributes_of_an_append_intent_entry_becomes_its_geometry(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let attributes = intern(database.pool()).await?;
    let outline = [encoded_geometry_element(0, attributes.outline, MEMBERED_POLYGON)];
    insert_append_intent(database.pool(), keys.store, &[temporal_entry(keys.temperature, &outline)]).await?;

    database.migrate_to_current().await?;

    let entries = Query::select()
        .column(name("entries"))
        .from(name("temporal_append_intents"))
        .to_owned()
        .to_query_scalar::<Vec<TemporalEntryRecord>>()
        .fetch_one(database.pool())
        .await?;
    let mut entries = entries.into_iter();
    let mut elements = entries.next().expect("the entry is queued").sub_attributes.unwrap_or_default().into_iter();
    let geometry = ReadGeometry::of_element(elements.next().expect("the outline is queued"))?;
    assert_eq!(geometry.form, written_form(POLYGON)?);
    assert_eq!(geometry.id(), Some("urn:ngsi-ld:Geometry:1"));
    assert!(entries.next().is_none());
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_string_among_the_sub_attributes_of_an_append_intent_entry_becomes_its_geometry);

async fn a_string_in_both_states_of_a_pending_change_becomes_its_geometry(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let attributes = intern(database.pool()).await?;
    let (state, previous) = (state_after(keys, attributes), state_before(keys, attributes));
    let touched = [ChangedInstance {
        kind: 2,
        attribute_key: attributes.footprint,
        dataset_id: None,
    }];
    insert_pending_change(database.pool(), keys.store, &update(&state, &previous, &touched)).await?;

    database.migrate_to_current().await?;

    let events = Query::select()
        .column(name("events"))
        .from(name("pending_side_effects"))
        .to_owned()
        .to_query_scalar::<Vec<PendingChangeEvent>>()
        .fetch_one(database.pool())
        .await?;
    let mut events = events.into_iter();
    let event = events.next().expect("the change is queued");
    assert_converted_after(event.entity_snapshot.expect("the change holds the state after it"))?;
    assert_converted_before(event.previous_snapshot.expect("the change holds the state before it"))?;
    assert!(events.next().is_none());
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_string_in_both_states_of_a_pending_change_becomes_its_geometry);

async fn a_string_in_both_states_of_a_notification_event_becomes_its_geometry(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, keys) = at(release).await?;
    let attributes = intern(database.pool()).await?;
    let (state, previous) = (state_after(keys, attributes), state_before(keys, attributes));
    let touched = [ChangedInstance {
        kind: 2,
        attribute_key: attributes.footprint,
        dataset_id: None,
    }];
    insert_notification_event(database.pool(), &update(&state, &previous, &touched)).await?;

    database.migrate_to_current().await?;

    let (after, before) = Query::select()
        .columns([name("entity_snapshot"), name("previous_snapshot")])
        .from(name("notification_events"))
        .to_owned()
        .to_query_as::<(Option<EntityStateRecord>, Option<EntityStateRecord>)>()
        .fetch_one(database.pool())
        .await?;
    assert_converted_after(after.expect("the event holds the state after it"))?;
    assert_converted_before(before.expect("the event holds the state before it"))?;
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_string_in_both_states_of_a_notification_event_becomes_its_geometry);
