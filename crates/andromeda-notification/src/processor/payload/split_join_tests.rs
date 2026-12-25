//! Clauses 4.3.6.7, 5.5.13 and 5.8.6: the linked Entity of a `join` is assembled where
//! the subscription's Entities are split, and read here alone where it is `localOnly`, in
//! a notification of a change and in a periodic one alike.

use crate::{
    interval_payload::PeriodicPayload,
    notifier_test_double::{NoEntities, entity_query_beside, offline_engine},
    processor::payload::{NotificationBuildParams, build_notification_data, cache::NotificationCompactionCache},
};
use andromeda_context_commit::{store_instant::StoreInstant, subscription_key::SubscriptionKey};
use andromeda_context_space::context_target::ContextTarget;
use andromeda_entity::query::{EntityQueryService, one_part_source::OnePartSource};
use andromeda_http_headers::media_type::ResponseMediaType;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_model::{
    entity_change::{EntityChange, EntityLifecycle},
    notification::NotificationData,
    subscription::Subscription,
};
use andromeda_ngsi_ld_query::filter::language_matching::LanguageMatching;
use andromeda_ngsi_ld_render::{geometry_selection::GeometrySelection, notification_data::DataShape};
use andromeda_subscription::{compilation::compile_subscription, notifying_since::NotifyingSince, stored_subscription::StoredSubscription};
use chrono::Utc;
use futures::future::join_all;
use sonic_rs::{JsonValueTrait, Value, json};
use std::sync::Arc;

/// The state the expanded `document` is.
fn state(document: &Value) -> EntityState {
    EntityState::from_slice(&sonic_rs::to_vec(document).expect("JSON")).expect("a stored state")
}

/// A Sensor in Room 1, which it declares to be a Room.
fn sensor() -> EntityState {
    state(&json!([{
        "@id": "urn:s:1",
        "@type": ["https://example.com/Sensor"],
        "https://example.com/room": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "urn:r:1"}],
            "https://uri.etsi.org/ngsi-ld/hasObjectType": [{"@id": "https://example.com/Room"}]
        }]
    }]))
}

/// A source with the `humidity` of Room 1.
fn part_of_the_room() -> Arc<OnePartSource> {
    let part = state(&json!([{
        "@id": "urn:r:1",
        "@type": ["https://example.com/Room"],
        "https://example.com/humidity": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 60}]
        }]
    }]));
    let information = sonic_rs::from_value(&json!({"entities": [{"type": "https://example.com/Room"}]})).expect("a registration block");
    let registration = "urn:ngsi-ld:ContextSourceRegistration:rooms".parse().expect("an identifier");
    Arc::new(OnePartSource::new(registration, information, part))
}

/// A tenant that stores no Room, beside `source`.
fn beside(source: Arc<OnePartSource>) -> Arc<EntityQueryService> {
    entity_query_beside(Arc::new(NoEntities), Some(source))
}

/// A Subscription joining inline, with `members` beside.
fn subscription(members: &[(&str, bool)]) -> Subscription {
    let mut subscription = json!({
        "id": "urn:ngsi-ld:Subscription:1",
        "type": "Subscription",
        "entities": [{"type": "https://example.com/Sensor"}],
        "notification": {"join": "inline", "endpoint": {"uri": "http://subscriber.example.org/notify", "accept": "application/json"}},
        "status": "active",
        "createdAt": "2024-01-01T00:00:00Z",
        "modifiedAt": "2024-01-01T00:00:00Z"
    });
    for (member, value) in members {
        subscription[*member] = json!(*value);
    }
    sonic_rs::from_value(&subscription).expect("a valid subscription")
}

const fn shape<'a>() -> DataShape<'a> {
    DataShape {
        media_type: ResponseMediaType::Json,
        selection: GeometrySelection::new(None, &[]),
        context: None,
    }
}

/// The `humidity` of the Room `data` nests under its Sensor.
fn joined_humidity(data: &NotificationData) -> Option<i64> {
    let written: Value = sonic_rs::from_str(&sonic_rs::to_string(data).expect("the data writes")).expect("JSON");
    written[0]["https://example.com/room"]["entity"]["https://example.com/humidity"]["value"].as_i64()
}

/// The `humidity` each of `count` notifications of one change of the Sensor, made at
/// once for Subscriptions like `subscription`, joins to it from `entity_query`.
async fn on_a_change(count: usize, subscription: Subscription, entity_query: &EntityQueryService) -> Vec<Option<i64>> {
    let since = StoreInstant::new(Utc::now());
    let stored = StoredSubscription {
        key: SubscriptionKey::try_from(1).expect("a valid key"),
        subscription,
        notifying_since: NotifyingSince {
            active: since,
            selected: since,
        },
    };
    let compiled = compile_subscription(&stored, LanguageMatching::TagEquality);
    let engine = offline_engine();
    let params = NotificationBuildParams {
        target: &ContextTarget::Live,
        engine: &engine,
        notified: &sensor(),
        previous: None,
        sys_attrs: None,
        sub: &compiled,
        change: &EntityChange::new(EntityLifecycle::Created, Vec::new()),
        occurred_at: Utc::now(),
        now: Utc::now(),
        entity_query,
        cache: &NotificationCompactionCache::default(),
    };
    let notified = (0..count).map(|_| async { joined_humidity(&build_notification_data(&params, shape()).await.expect("the Sensor is notified")) });
    join_all(notified).await
}

/// The `humidity` a periodic notification of the Sensor joins to it from `entity_query`.
async fn on_an_interval(subscription: &Subscription, entity_query: &EntityQueryService) -> Option<i64> {
    let payload = PeriodicPayload {
        target: &ContextTarget::Live,
        engine: &offline_engine(),
        entity_system_times: &NoEntities,
        entity_query,
        at: Utc::now(),
    };
    let data = payload.entities(subscription, vec![sensor()], shape()).await;
    joined_humidity(&data.expect("the Sensor is notified"))
}

/// The source holds a part and no whole Room, so only a join that assembles shows it.
/// Table 5.2.12-1: `splitEntities` "does not apply in case localOnly is true", and
/// without one the default of the deployment decides, whole Entities here.
#[tokio::test]
async fn a_notification_joins_assembled_entities_where_its_subscription_says_they_are_split() {
    for (members, humidity) in [
        (&[("splitEntities", true)][..], Some(60)),
        (&[("splitEntities", false)], None),
        (&[], None),
        (&[("splitEntities", true), ("localOnly", true)], None),
        (&[("splitEntities", true), ("localOnly", false)], Some(60)),
    ] {
        let on_a_change = on_a_change(1, subscription(members), &beside(part_of_the_room())).await;
        pretty_assertions::assert_eq!(on_a_change, [humidity], "on a change: {members:?}");
        let on_an_interval = on_an_interval(&subscription(members), &beside(part_of_the_room())).await;
        pretty_assertions::assert_eq!(on_an_interval, humidity, "on an interval: {members:?}");
    }
}

/// Clause 5.5.13: a `localOnly` subscription uses no registration, whatever its
/// `splitEntities` says, so its join asks no source for a Room that isn't stored here.
/// Any other asks once.
#[tokio::test]
async fn a_local_only_subscription_asks_no_source_for_a_linked_entity() {
    for split in [None, Some(false), Some(true)] {
        for (local_only, asked) in [(true, 0), (false, 1)] {
            let members: Vec<(&str, bool)> = split
                .map(|split| ("splitEntities", split))
                .into_iter()
                .chain([("localOnly", local_only)])
                .collect();
            let source = part_of_the_room();
            on_a_change(1, subscription(&members), &beside(Arc::clone(&source))).await;
            pretty_assertions::assert_eq!(source.asked(), asked, "on a change: {members:?}");
            on_an_interval(&subscription(&members), &beside(Arc::clone(&source))).await;
            pretty_assertions::assert_eq!(source.asked(), 2 * asked, "on an interval: {members:?}");
        }
    }
}

/// Every Subscription like another that one change notifies joins the same linked
/// Entities, so a source is asked for them once, whole or split.
#[tokio::test]
async fn subscriptions_alike_ask_a_source_once_for_one_change() {
    for split in [false, true] {
        let source = part_of_the_room();
        let joined = on_a_change(20, subscription(&[("splitEntities", split)]), &beside(Arc::clone(&source))).await;
        pretty_assertions::assert_eq!(joined, vec![split.then_some(60); 20]);
        pretty_assertions::assert_eq!(source.asked(), 1, "split {split}");
    }
}
