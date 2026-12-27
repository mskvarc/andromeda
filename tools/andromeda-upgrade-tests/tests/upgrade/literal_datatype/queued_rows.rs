//! A queued Entity state and a queued temporal entry whose value's own
//! datatype and `valueType` are both declared hold the kind its own datatype
//! gives it.

use crate::{
    fixtures::{
        current_state::{intern_attribute, intern_type},
        queues::{QueuedChange, entity_state_of, insert_append_intent, insert_notification_event, temporal_entry},
        rehearsal::at,
        statements::read_documents,
        test_error::UpgradeTestError,
    },
    literal_datatype::held_columns::intern_datatypes,
};
use andromeda_upgrade_tests::release_schema::SealedRelease;
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};

/// The fields of the queued instance or entry `held` the upgrade may change.
fn held_fields(held: &Value) -> Value {
    json!({
        "value_kind": held["value_kind"],
        "value_number": held["value_number"],
        "value_string": held["value_string"],
        "value_boolean": held["value_boolean"],
    })
}

async fn a_queued_value_moves_to_the_kind_its_own_datatype_gives_it(release: SealedRelease) -> Result<(), UpgradeTestError> {
    let (mut database, _) = at(release).await?;
    let pool = database.pool();
    let keys = intern_datatypes(pool).await?;
    let counter = intern_type(pool, "https://example.org/Counter").await?;
    let count = intern_attribute(pool, "https://example.org/count").await?;
    let instance = json!({
        "created_at": "2025-01-27T21:00:00Z",
        "modified_at": "2025-01-27T21:00:00Z",
        "attribute_name_key": count,
        "ordinal": 0,
        "attribute_kind": 1,
        "value_kind": 2,
        "value_string": "04",
        "value_datatype_key": keys.integer,
        "value_type_key": keys.count,
        "dataset_key": ""
    });
    let state = entity_state_of(counter, &[instance]);
    insert_notification_event(pool, &QueuedChange::creating(&state)).await?;
    let mut entry = temporal_entry(count, &[]);
    entry["value_kind"] = json!(2);
    entry["value_number"] = Value::new();
    entry["value_string"] = json!("1");
    entry["value_datatype_key"] = json!(keys.boolean);
    entry["value_type_key"] = json!(keys.count);
    insert_append_intent(pool, counter, &[entry]).await?;

    database.migrate_to_current().await?;

    let snapshots = read_documents(database.pool(), "notification_events", "entity_snapshot", "event_key", None).await?;
    let snapshot = snapshots.first().cloned().flatten().expect("the event is queued");
    assert_eq!(
        held_fields(&snapshot["instances"][0]),
        json!({"value_kind": 10, "value_number": 4, "value_string": null, "value_boolean": null})
    );
    let intents = read_documents(database.pool(), "temporal_append_intents", "entries", "intent_key", None).await?;
    let entries = intents.first().cloned().flatten().expect("the intent is queued");
    assert_eq!(
        held_fields(&entries[0]),
        json!({"value_kind": 11, "value_number": null, "value_string": null, "value_boolean": true})
    );
    database.drop_database().await?;
    Ok(())
}

crate::from_each_release_before_v1_1_2!(a_queued_value_moves_to_the_kind_its_own_datatype_gives_it);
