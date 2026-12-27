//! What the distributed subscription side does with a notification a source
//! posts under the identifier of the copy it holds (clause 5.8.6), run against
//! a service wired to in-memory doubles.

use crate::reassembly_harness::{
    ReassemblyScene,
    SceneSpec,
    answering_source::AnsweringSource,
    copy_subscription,
    default_iri,
    identifier,
    sender_registration,
    subscribing_source::SubscribingSource,
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_query::projection::written_projection_list::WrittenProjectionList;
use andromeda_subscription::forwarding_hook::ForwardedCopy;
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Object, Value, json};

/// The type of a Property in the stored form of an entity.
const PROPERTY: &str = "https://uri.etsi.org/ngsi-ld/Property";

/// The member of a stored Property that holds its value.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// A `Vehicle` of the entity `id` in the compact form a source notifies it in,
/// holding `attributes`.
fn compact_vehicle(id: &str, attributes: &[(&str, Value)]) -> Value {
    let mut entity = Object::new();
    entity.insert("id", json!(id));
    entity.insert("type", json!("Vehicle"));
    for (name, node) in attributes {
        entity.insert(name, node.clone());
    }
    Value::from(entity)
}

/// A Property of `value` in the compact form.
fn property(value: &Value) -> Value {
    json!({"type": "Property", "value": value})
}

/// A `Vehicle` of the entity `id` as this broker stores it, holding Properties
/// of `attributes`.
fn held_vehicle(id: &str, attributes: &[(&str, Value)]) -> EntityState {
    let mut node = Object::new();
    node.insert("@id", json!(id));
    node.insert("@type", json!([default_iri("Vehicle")]));
    for (name, value) in attributes {
        node.insert(&default_iri(name), json!([{"@type": [PROPERTY], HAS_VALUE: [{"@value": value}]}]));
    }
    EntityState::from_slice(&sonic_rs::to_vec(&json!([node])).expect("the entity writes")).expect("a stored entity decodes")
}

/// The notification a source posts under the copy it holds, carrying `data`.
fn notification(data: &Value) -> Value {
    json!({
        "id": "urn:ngsi-ld:Notification:inbound",
        "type": "Notification",
        "subscriptionId": copy_subscription().as_str(),
        "notifiedAt": "2026-10-06T12:00:00Z",
        "data": data
    })
}

/// The entities of the notification the local subscriber was sent, none when it
/// was sent no notification.
async fn relayed(scene: &mut ReassemblyScene) -> Vec<Value> {
    scene
        .delivered()
        .await
        .and_then(|sent| sent["data"].as_array().map(|data| data.iter().cloned().collect()))
        .unwrap_or_default()
}

/// The identifiers of `entities`, in order.
fn ids(entities: &[Value]) -> Vec<&str> {
    entities.iter().filter_map(|entity| entity["id"].as_str()).collect()
}

/// The stored form of a `pick` or `omit`, one list per element.
fn stored_projection(lists: &[&str]) -> Value {
    let parsed: Vec<WrittenProjectionList> = lists.iter().map(|raw| raw.parse().expect("a valid projection list")).collect();
    sonic_rs::to_string(&parsed)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the projection serializes")
}

/// Table 5.3.1-1 and clause 5.8.6: an entity that cannot be read leaves the
/// copy, the other entities of the notification are still relayed, and the
/// subscriber is sent one notification.
#[tokio::test]
async fn a_bad_entity_does_not_stop_the_others() {
    let mut scene = ReassemblyScene::start(SceneSpec::default()).await;
    let data = json!([
        compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))]),
        {"id": "urn:ngsi-ld:Vehicle:2", "speed": property(&json!(41))},
        compact_vehicle("urn:ngsi-ld:Vehicle:3", &[("speed", property(&json!(42)))])
    ]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    pretty_assertions::assert_eq!(ids(&entities), vec!["urn:ngsi-ld:Vehicle:1", "urn:ngsi-ld:Vehicle:3"]);
    pretty_assertions::assert_eq!((scene.slots_claimed(), scene.deliveries_succeeded()), (1, 1));
}

/// Clause 6.3.2: a notified entity holds no more values than one a client may
/// write, a million by default. One holding more leaves the copy as an entity
/// that cannot be read does.
#[tokio::test]
async fn an_entity_past_the_value_limit_does_not_stop_the_others() {
    let mut scene = ReassemblyScene::start(SceneSpec::default()).await;
    let numbers = format!("[7{}]", ",7".repeat(1_000_000));
    let numbers: Value = sonic_rs::from_str(&numbers).expect("an array");
    let data = json!([
        compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&numbers))]),
        compact_vehicle("urn:ngsi-ld:Vehicle:2", &[("speed", property(&json!(42)))])
    ]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    pretty_assertions::assert_eq!(ids(&entities), vec!["urn:ngsi-ld:Vehicle:2"]);
}

/// Clause 5.8.1.4: a local subscription whose `expiresAt` has been reached
/// sends nothing, so a copy a source still notifies is dropped before its
/// slot is claimed.
#[tokio::test]
async fn a_copy_relayed_after_the_local_expires_at_sends_nothing() {
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"expiresAt": "2020-06-01T00:00:00Z"}),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))])]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    pretty_assertions::assert_eq!(relayed(&mut scene).await, Vec::<Value>::new());
    pretty_assertions::assert_eq!((scene.slots_claimed(), scene.deliveries_succeeded()), (0, 0));
}

/// A local subscription whose `expiresAt` lies ahead still relays the copy.
#[tokio::test]
async fn a_copy_relayed_before_the_local_expires_at_is_sent() {
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"expiresAt": "2999-01-01T00:00:00Z"}),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))])]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), vec!["urn:ngsi-ld:Vehicle:1"]);
    pretty_assertions::assert_eq!((scene.slots_claimed(), scene.deliveries_succeeded()), (1, 1));
}

/// Clause 5.8.6: with `splitEntities` the part the sender notified is completed
/// from this broker's own copy and from every other holder, never from the
/// sender itself, which already supplied its part.
#[tokio::test]
async fn split_entities_merge_local_and_other_holders() {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let sender = AnsweringSource::start(&sender_registration()).await;
    let third = AnsweringSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:third")).await;
    third.answer(&id, &compact_vehicle(id.as_str(), &[("temp", property(&json!(21)))])).await;
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"splitEntities": true}),
        held: vec![held_vehicle(id.as_str(), &[("name", json!("Roadster"))])],
        registrations: vec![sender.registration(), third.registration()],
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(id.as_str(), &[("speed", property(&json!(40)))])]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    pretty_assertions::assert_eq!(entity["speed"]["value"], json!(40), "the sender's part: {entity}");
    pretty_assertions::assert_eq!(entity["name"]["value"], json!("Roadster"), "this broker's part: {entity}");
    pretty_assertions::assert_eq!(entity["temp"]["value"], json!(21), "the third holder's part: {entity}");
    pretty_assertions::assert_eq!(sender.requests().await, 0, "the sender is not asked for what it just sent");
}

/// The entity a split part deleting `owner` as `deleted` is relayed as, in
/// `format`, once completed from this broker's copy, which still holds `owner`
/// as its default instance.
async fn completed_deletion(deleted: Value, format: &str) -> Value {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"splitEntities": true, "notification": {"format": format}}),
        held: vec![held_vehicle(id.as_str(), &[("owner", json!("Ada")), ("name", json!("Roadster"))])],
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(id.as_str(), &[("owner", deleted), ("speed", property(&json!(40)))])]);
    scene.post(&notification(&data)).await.expect("the notification is handled");
    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    entity.clone()
}

/// Clause 5.8.6 with clause 4.5.0: an instance of a `datasetId` the split
/// part reports deleted in the object form is relayed beside the default
/// instance this broker holds, which the deletion leaves alone (clause
/// 4.5.5).
#[tokio::test]
async fn an_instance_deletion_of_a_split_part_is_relayed_beside_the_instance_this_broker_holds() {
    let deleted = json!({"type": "Property", "value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"});
    let normalized = completed_deletion(deleted.clone(), "normalized").await;
    pretty_assertions::assert_eq!(
        normalized["owner"],
        json!([{"type": "Property", "value": "Ada"}, {"type": "Property", "value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"}]),
        "{normalized}"
    );
    let simplified = completed_deletion(deleted, "simplified").await;
    pretty_assertions::assert_eq!(
        simplified["owner"],
        json!({"dataset": {"@none": "Ada", "urn:ngsi-ld:Dataset:gps": "urn:ngsi-ld:null"}}),
        "{simplified}"
    );
}

/// Clause 5.8.6: the object form without a `datasetId` reports the default
/// instance deleted, which takes the place of the default instance this broker
/// holds.
#[tokio::test]
async fn a_default_instance_deletion_of_a_split_part_replaces_the_instance_this_broker_holds() {
    let normalized = completed_deletion(
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2026-10-06T12:00:00Z"}),
        "normalized",
    )
    .await;
    pretty_assertions::assert_eq!(
        normalized["owner"],
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2026-10-06T12:00:00Z"}),
        "{normalized}"
    );
}

/// Clause 4.5.0 with JSON-LD 1.1 expansion: a split part reporting `owner`
/// deleted by a node reference to the Null reports the whole attribute
/// deleted, as the bare Null does, in every representation.
#[tokio::test]
async fn a_null_reference_deletion_of_a_split_part_is_relayed_as_the_bare_null() {
    for format in ["normalized", "concise", "simplified"] {
        let entity = completed_deletion(json!({"@id": "urn:ngsi-ld:null"}), format).await;
        pretty_assertions::assert_eq!(entity["owner"], json!("urn:ngsi-ld:null"), "{format}: {entity}");
    }
}

/// Clause 5.8.6: a source reports a deleted attribute as "only the name of the
/// attribute as key and the URI "urn:ngsi-ld:null" as value", and a split part
/// completed from this broker's copy relays the deletion although this broker
/// still holds the attribute.
#[tokio::test]
async fn a_bare_null_deletion_of_a_split_part_is_relayed_bare_although_this_broker_holds_the_attribute() {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"splitEntities": true}),
        held: vec![held_vehicle(id.as_str(), &[("owner", json!("Ada")), ("name", json!("Roadster"))])],
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(
        id.as_str(),
        &[("owner", json!("urn:ngsi-ld:null")), ("speed", property(&json!(40)))]
    )]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    pretty_assertions::assert_eq!(entity["owner"], json!("urn:ngsi-ld:null"), "the notified deletion: {entity}");
    pretty_assertions::assert_eq!(entity["name"]["value"], json!("Roadster"), "this broker's part: {entity}");
}

/// Table 5.2.14-1 `showChanges` with clause 5.8.6: the copy at the source asks
/// for the previous values, which only the source holds, and the relayed copy
/// carries them when the local subscription asks for them and never
/// otherwise.
#[tokio::test]
async fn relayed_previous_values_follow_the_local_show_changes() {
    for show_changes in [true, false] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"notification": {"format": "normalized", "showChanges": show_changes}}),
            ..SceneSpec::default()
        })
        .await;
        let data = json!([compact_vehicle(
            "urn:ngsi-ld:Vehicle:1",
            &[
                ("speed", json!({"type": "Property", "value": 5, "previousValue": 4})),
                (
                    "owner",
                    json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:b", "previousObject": "urn:ngsi-ld:Person:a"})
                )
            ]
        )]);

        scene.post(&notification(&data)).await.expect("the notification is handled");

        let entities = relayed(&mut scene).await;
        let [entity] = entities.as_slice() else {
            panic!("one entity is relayed, got {entities:?}");
        };
        let (speed, owner) = if show_changes {
            (
                json!({"type": "Property", "value": 5, "previousValue": 4}),
                json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:b", "previousObject": "urn:ngsi-ld:Person:a"}),
            )
        } else {
            (
                json!({"type": "Property", "value": 5}),
                json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:b"}),
            )
        };
        pretty_assertions::assert_eq!(entity["speed"], speed, "showChanges {show_changes}: {entity}");
        pretty_assertions::assert_eq!(entity["owner"], owner, "showChanges {show_changes}: {entity}");
    }
}

/// Clause 5.8.6: under `showChanges` a source notifies a deleted instance as an
/// object whose value is the NGSI-LD Null beside its previous value. A split
/// part is still completed from the other holders: the deletion replaces the
/// instance of its `datasetId` they hold, their other instances stay, and the
/// deletion is relayed with the previous value the source reported.
#[tokio::test]
async fn an_instance_deletion_with_its_previous_value_survives_split_reassembly() {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let sender = AnsweringSource::start(&sender_registration()).await;
    let third = AnsweringSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:third")).await;
    third
        .answer(
            &id,
            &compact_vehicle(
                id.as_str(),
                &[("speed", json!({"type": "Property", "value": 60, "datasetId": "urn:ngsi-ld:Dataset:kmh"}))],
            ),
        )
        .await;
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"splitEntities": true, "notification": {"format": "normalized", "showChanges": true}}),
        held: vec![held_vehicle(id.as_str(), &[("speed", json!(40)), ("name", json!("Roadster"))])],
        registrations: vec![sender.registration(), third.registration()],
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(
        id.as_str(),
        &[("speed", json!({"type": "Property", "value": "urn:ngsi-ld:null", "previousValue": 40}))]
    )]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    pretty_assertions::assert_eq!(
        entity["speed"],
        json!([
            {"type": "Property", "value": 60, "datasetId": "urn:ngsi-ld:Dataset:kmh"},
            {"type": "Property", "value": "urn:ngsi-ld:null", "previousValue": 40}
        ]),
        "{entity}"
    );
    pretty_assertions::assert_eq!(entity["name"]["value"], json!("Roadster"), "this broker's part: {entity}");
}

/// Clause 5.8.6: the local subscription's filters are decided on the entity as
/// completed, so an entity whose part alone fails the `q` is relayed when the
/// other holders' members satisfy it, and dropped when they do not.
#[tokio::test]
async fn filters_run_on_the_merged_state() {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let q = format!("\"{}\"==\"red\"", default_iri("colour"));
    for (colour, expected) in [("red", vec![id.as_str()]), ("blue", Vec::new())] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": true, "q": q}),
            held: vec![held_vehicle(id.as_str(), &[("colour", json!(colour))])],
            ..SceneSpec::default()
        })
        .await;
        let data = json!([compact_vehicle(id.as_str(), &[("speed", property(&json!(40)))])]);

        scene.post(&notification(&data)).await.expect("the notification is handled");

        let entities = relayed(&mut scene).await;
        pretty_assertions::assert_eq!(ids(&entities), expected, "the local copy is {colour}");
    }
}

/// Clause 5.8.6: without split entities the notification is copied as it
/// arrived, so a `q` whose hop the source followed to an entity it holds is
/// not decided again. Neither an entity this broker does not hold nor one it
/// holds with another value takes the relayed entity out of the copy.
#[tokio::test]
async fn a_hop_the_source_followed_is_not_followed_again_in_this_broker_store() {
    let leader = "urn:ngsi-ld:Vehicle:leader";
    let q = format!("\"{}\"{{\"{}\"}}>30", default_iri("follows"), default_iri("speed"));
    for held in [Vec::new(), vec![held_vehicle(leader, &[("speed", json!(20))])]] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": false, "q": q}),
            held,
            ..SceneSpec::default()
        })
        .await;
        let data = json!([compact_vehicle(
            "urn:ngsi-ld:Vehicle:1",
            &[("follows", json!({"type": "Relationship", "object": leader})), ("fuel", property(&json!(79)))]
        )]);

        scene.post(&notification(&data)).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), vec!["urn:ngsi-ld:Vehicle:1"]);
    }
}

/// Clauses 5.8.1.4 and 5.8.6: `q`, `geoQ` and `scopeQ` stay in the copy
/// without split entities and the source decides them, whatever the entity it
/// notified holds. The `datasetId` of the copy leaves an instance out, and a
/// deletion the value it removed. With split entities the copy carries none
/// of the three, and this broker decides each on the completed entity.
#[tokio::test]
async fn each_filter_is_decided_by_the_broker_the_copy_leaves_it_to() {
    let point = json!({"geometry": "Point", "coordinates": [4, 52], "georel": "near;maxDistance==100", "geoproperty": default_iri("place")});
    let speed_above_ten = format!("\"{}\">10", default_iri("speed"));
    for filter in [json!({"q": speed_above_ten}), json!({"geoQ": point}), json!({"scopeQ": "/fleet"})] {
        for (split, expected) in [(false, vec!["urn:ngsi-ld:Vehicle:1"]), (true, Vec::new())] {
            let mut members = filter.clone();
            members["splitEntities"] = json!(split);
            let mut scene = ReassemblyScene::start(SceneSpec {
                subscription_members: members,
                ..SceneSpec::default()
            })
            .await;
            let data = json!([compact_vehicle(
                "urn:ngsi-ld:Vehicle:1",
                &[("speed", json!("urn:ngsi-ld:null")), ("fuel", property(&json!(12)))]
            )]);

            scene.post(&notification(&data)).await.expect("the notification is handled");

            pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), expected, "{filter} with splitEntities {split}");
        }
    }
}

/// Clause 5.8.6 leaves the filters to the source because its copy carries them
/// (clause 5.8.1.4). A copy owed an update may carry others or none, so what
/// it notifies has to meet the local `q` as well until its source took the
/// update.
#[tokio::test]
async fn an_outdated_copy_relays_only_what_the_local_filters_admit() {
    let q = format!("\"{}\">10", default_iri("speed"));
    for (outdated, expected) in [
        (false, vec!["urn:ngsi-ld:Vehicle:slow", "urn:ngsi-ld:Vehicle:fast"]),
        (true, vec!["urn:ngsi-ld:Vehicle:fast"]),
    ] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"q": q}),
            copies: vec![ForwardedCopy {
                registration: sender_registration(),
                remote_subscription: copy_subscription(),
            }],
            ..SceneSpec::default()
        })
        .await;
        if outdated {
            scene.adopt_terms_in_force().await.expect("the terms are adopted");
        }
        let data = json!([
            compact_vehicle("urn:ngsi-ld:Vehicle:slow", &[("speed", property(&json!(5)))]),
            compact_vehicle("urn:ngsi-ld:Vehicle:fast", &[("speed", property(&json!(40)))])
        ]);

        scene.post(&notification(&data)).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), expected, "outdated {outdated}");
    }
}

/// A copy owed an update is asked by its source's earlier state of the
/// subscription whether to notify, so what the subscription does not ask for is
/// dropped here as far as a notification tells it: a deletion its triggers leave
/// out, an entity that stands for a subscription to deletions alone, and an
/// entity holding none of the watched Attributes. A copy that owes nothing is
/// not judged again.
#[tokio::test]
async fn an_outdated_copy_relays_no_change_the_subscription_does_not_ask_for() {
    let deleted = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "deletedAt": "2026-10-06T12:00:00Z"});
    let changed = compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))]);
    let without_speed = compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", json!("urn:ngsi-ld:null")), ("fuel", property(&json!(12)))]);
    let watching = |name: &str| json!({"watchedAttributes": [default_iri(name)]});
    for (members, notified, relayed_when_outdated) in [
        (json!({"notificationTrigger": ["entityDeleted"]}), &deleted, true),
        (json!({"notificationTrigger": ["entityDeleted"]}), &changed, false),
        (json!({}), &deleted, false),
        (json!({"notificationTrigger": ["attributeDeleted"]}), &without_speed, true),
        (json!({"notificationTrigger": ["attributeDeleted"]}), &changed, false),
        (watching("speed"), &changed, true),
        (watching("colour"), &changed, false),
    ] {
        for outdated in [false, true] {
            let mut scene = ReassemblyScene::start(SceneSpec {
                subscription_members: members.clone(),
                copies: vec![ForwardedCopy {
                    registration: sender_registration(),
                    remote_subscription: copy_subscription(),
                }],
                ..SceneSpec::default()
            })
            .await;
            if outdated {
                scene.maps().owe_subscription_update();
            }

            scene.post(&notification(&json!([notified]))).await.expect("the notification is handled");

            pretty_assertions::assert_eq!(
                relayed(&mut scene).await.len(),
                usize::from(!outdated || relayed_when_outdated),
                "{members}, outdated {outdated}: {notified}"
            );
        }
    }
}

/// Table 4.3.6.8-1 gives an Entity its Scope from 1.4, so a source of an earlier
/// version cannot decide the `scopeQ`. Its copy is not sent one, and this broker
/// decides it on what the source notifies, while a source that knows Scopes is
/// left to it.
#[tokio::test]
async fn a_filter_the_version_of_the_sender_does_not_know_is_decided_here() {
    for (version, relayed_ids) in [("1.3", Vec::new()), ("1.8", vec!["urn:ngsi-ld:Vehicle:1"])] {
        let source = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:older")).await;
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"scopeQ": "/fleet"}),
            ..SceneSpec::default()
        })
        .await;
        scene.place_at(&source.stored_conforming_to(version)).await.expect("the copy is placed");
        let placed = source.placed().await;
        pretty_assertions::assert_eq!(placed[0].get("scopeQ").is_some(), !relayed_ids.is_empty(), "{version}: {placed:?}");

        let speed = "https://example.org/terms/speed";
        let mut posted = notification(&json!([compact_vehicle("urn:ngsi-ld:Vehicle:1", &[(speed, property(&json!(40)))])]));
        posted["subscriptionId"] = placed[0]["id"].clone();
        scene.post(&posted).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), relayed_ids, "{version}");
    }
}

/// Clause 5.8.6 notifies the entity merged from its holders, so a source that
/// deletes its part of a split entity has not deleted the entity while this
/// broker or another source still holds the rest. The deletion is relayed once
/// nobody does.
#[tokio::test]
async fn the_deletion_of_one_part_of_a_split_entity_is_no_deletion_of_the_entity() {
    let vehicle = "urn:ngsi-ld:Vehicle:1";
    let deleted = json!({"id": vehicle, "type": "Vehicle", "deletedAt": "2026-10-06T12:00:00Z"});
    let other = AnsweringSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:other")).await;
    other
        .answer(&identifier(vehicle), &compact_vehicle(vehicle, &[("colour", property(&json!("red")))]))
        .await;
    let held_here = || vec![held_vehicle(vehicle, &[("colour", json!("red"))])];
    for (held, registrations, expected) in [
        (held_here(), Vec::new(), Vec::new()),
        (Vec::new(), vec![other.registration()], Vec::new()),
        (Vec::new(), Vec::new(), vec![deleted.clone()]),
    ] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": true, "notificationTrigger": ["entityDeleted"]}),
            sender_information: naming_speed(),
            held,
            registrations,
            ..SceneSpec::default()
        })
        .await;

        scene.post(&notification(&json!([deleted]))).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(relayed(&mut scene).await, expected);
    }
}

/// A deletion reported with the Attributes the part held (clause 5.8.6,
/// `showChanges`) tells of a change of the entity that still stands: it lost
/// those Attributes. It is relayed with them deleted and what the other holder
/// has, and without a `deletedAt`.
#[tokio::test]
async fn the_attributes_a_deleted_part_held_are_relayed_as_deleted_from_the_entity_that_stands() {
    let vehicle = "urn:ngsi-ld:Vehicle:1";
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({
            "splitEntities": true,
            "notificationTrigger": ["entityDeleted"],
            "notification": {"format": "normalized", "showChanges": true}
        }),
        held: vec![held_vehicle(vehicle, &[("colour", json!("red"))])],
        ..SceneSpec::default()
    })
    .await;
    let mut deleted = compact_vehicle(
        vehicle,
        &[("speed", json!({"type": "Property", "value": "urn:ngsi-ld:null", "previousValue": 40}))],
    );
    deleted["deletedAt"] = json!("2026-10-06T12:00:00Z");

    scene.post(&notification(&json!([deleted]))).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    pretty_assertions::assert_eq!(ids(&entities), vec![vehicle]);
    assert!(entities[0].get("deletedAt").is_none(), "{entities:?}");
    pretty_assertions::assert_eq!(entities[0]["speed"]["value"], json!("urn:ngsi-ld:null"));
    pretty_assertions::assert_eq!(entities[0]["speed"]["previousValue"], json!(40));
    pretty_assertions::assert_eq!(entities[0]["colour"]["value"], json!("red"));
}

/// Clause 5.8.6: "only the deletedAt system property" reports a deleted
/// entity, which holds nothing a `q` could be decided on and no Attribute the
/// sender's registration names. The source decided the `q` before the
/// deletion, so the deletion is relayed as it was reported.
#[tokio::test]
async fn the_deletion_of_an_entity_the_source_matched_is_relayed() {
    let q = format!("\"{}\">10", default_iri("speed"));
    for sender_information in [Value::default(), naming_speed()] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": false, "q": q, "notificationTrigger": ["entityDeleted"]}),
            sender_information,
            ..SceneSpec::default()
        })
        .await;
        let deleted = json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "deletedAt": "2026-10-06T12:00:00Z"});

        scene.post(&notification(&json!([deleted]))).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(relayed(&mut scene).await, vec![deleted]);
    }
}

/// Clause 5.12 takes a local `idPattern` and a registered one as matching, and
/// the copy then carries the registered pattern alone, so the local selectors
/// decide each relayed entity as they decide a local change.
#[tokio::test]
async fn a_relayed_entity_the_local_selectors_do_not_select_leaves_the_copy() {
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"entities": [{"type": default_iri("Vehicle"), "idPattern": "^urn:ngsi-ld:Vehicle:1$"}]}),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([
        compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))]),
        compact_vehicle("urn:ngsi-ld:Vehicle:2", &[("speed", property(&json!(41)))])
    ]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), vec!["urn:ngsi-ld:Vehicle:1"]);
}

/// The `information` of a sender registration of every `Vehicle` naming the
/// Property `speed`.
fn naming_speed() -> Value {
    json!([{"entities": [{"type": default_iri("Vehicle")}], "propertyNames": [default_iri("speed")]}])
}

/// Clause 4.3.6.1: a source notifies every Attribute it holds of an entity, the
/// copy carrying no `notification.attributes` (clause 5.8.1.4), and this broker
/// relays only those its sender's registration names, with split entities or
/// without.
#[tokio::test]
async fn a_relayed_entity_keeps_only_the_attributes_its_sender_registration_names() {
    for split in [false, true] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": split}),
            sender_information: naming_speed(),
            ..SceneSpec::default()
        })
        .await;
        let data = json!([compact_vehicle(
            "urn:ngsi-ld:Vehicle:1",
            &[("speed", property(&json!(40))), ("fuel", property(&json!(12)))]
        )]);

        scene.post(&notification(&data)).await.expect("the notification is handled");

        let entities = relayed(&mut scene).await;
        let [entity] = entities.as_slice() else {
            panic!("one entity is relayed with splitEntities {split}, got {entities:?}");
        };
        pretty_assertions::assert_eq!(entity["speed"]["value"], json!(40), "splitEntities {split}: {entity}");
        assert!(entity.get("fuel").is_none(), "splitEntities {split}: {entity}");
    }
}

/// Clause 4.3.6.1: an entity of which the sender's registration covers no
/// Attribute is no part of what this broker relays.
#[tokio::test]
async fn an_entity_its_sender_registration_covers_nothing_of_is_not_relayed() {
    let mut scene = ReassemblyScene::start(SceneSpec {
        sender_information: naming_speed(),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([
        compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))]),
        compact_vehicle("urn:ngsi-ld:Vehicle:2", &[("fuel", property(&json!(12)))])
    ]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), vec!["urn:ngsi-ld:Vehicle:1"]);
}

/// Clause 5.8.1.4 keeps `q` in the copy only without split entities, where the
/// source decides it on the entity it holds, whatever of that the registration
/// covers. With split entities the `q` is decided on the completed entity,
/// which holds only what each registration covers (clause 5.8.6).
#[tokio::test]
async fn a_q_over_an_attribute_the_sender_does_not_cover_is_decided_where_the_copy_carries_it() {
    let q = format!("\"{}\">10", default_iri("fuel"));
    for (split, expected) in [(false, vec!["urn:ngsi-ld:Vehicle:1"]), (true, Vec::new())] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": split, "q": q}),
            sender_information: naming_speed(),
            ..SceneSpec::default()
        })
        .await;
        let data = json!([compact_vehicle(
            "urn:ngsi-ld:Vehicle:1",
            &[("speed", property(&json!(40))), ("fuel", property(&json!(12)))]
        )]);

        scene.post(&notification(&data)).await.expect("the notification is handled");

        let entities = relayed(&mut scene).await;
        pretty_assertions::assert_eq!(ids(&entities), expected, "splitEntities {split}");
        assert!(
            entities.iter().all(|entity| entity.get("fuel").is_none()),
            "splitEntities {split}: {entities:?}"
        );
    }
}

/// Clause 4.3.6.1: what a source notifies is taken only as its registration
/// covers it, so a notification under a copy whose registration no longer
/// exists relays nothing.
#[tokio::test]
async fn a_notification_under_a_copy_whose_registration_is_gone_relays_nothing() {
    let source = SubscribingSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:gone")).await;
    let mut scene = ReassemblyScene::start(SceneSpec { ..SceneSpec::default() }).await;
    scene.place_at(&source.stored()).await.expect("the copy is placed");
    scene.registrations().remove(&source.stored().id);
    let claimed = scene.maps().claimed();
    let copy = &claimed.first().expect("a copy was claimed").remote_subscription;
    let mut posted = notification(&json!([compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))])]));
    posted["subscriptionId"] = json!(copy.as_str());

    scene.post(&posted).await.expect("the notification is handled");

    assert!(scene.delivered().await.is_none(), "nothing is relayed");
    pretty_assertions::assert_eq!(scene.slots_claimed(), 0);
}

/// Clauses 4.21 and 5.8.6: `pick` narrows a relayed entity as it narrows a
/// local one, so `type` is gone and `id` stays, whatever the list says.
#[tokio::test]
async fn the_structural_projection_applies() {
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"notification": {
            "format": "normalized",
            "pick": stored_projection(&["id", default_iri("speed")])
        }}),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(
        "urn:ngsi-ld:Vehicle:1",
        &[("speed", property(&json!(40))), ("colour", property(&json!("red")))]
    )]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    let mut members: Vec<&str> = entity.as_object().into_iter().flatten().map(|(name, _)| name).collect();
    members.sort_unstable();
    pretty_assertions::assert_eq!(members, vec!["id", "speed"], "{entity}");
}

/// Clause 5.8.6: a relayed entity is written as a local one is, so a
/// Relationship target the source percent-encoded keeps the spelling it was
/// sent with (RFC 3986 section 6.2.2.2).
#[tokio::test]
async fn relayed_targets_keep_their_percent_encoding() {
    let mut scene = ReassemblyScene::start(SceneSpec::default()).await;
    let data = json!([compact_vehicle(
        "urn:ngsi-ld:Vehicle:1",
        &[("owner", json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:a%3Ab"}))]
    )]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    pretty_assertions::assert_eq!(entity["owner"]["object"], json!("urn:ngsi-ld:Person:a%3Ab"), "{entity}");
}

/// Clause 5.8.6 and Table 4.3.6.8-1: a subscription declaring
/// `ngsildConformance` has every Entity it sends amended to that version, a
/// relayed one included: below 1.3 an instance has no `observedAt`, and below
/// 1.4 a `LanguageProperty` is a Property.
#[tokio::test]
async fn conformance_applies_through_the_walk() {
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"ngsildConformance": "1.0"}),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(
        "urn:ngsi-ld:Vehicle:1",
        &[
            ("speed", json!({"type": "Property", "value": 20, "observedAt": "2025-01-01T00:00:00Z"})),
            ("name", json!({"type": "LanguageProperty", "languageMap": {"en": "Tower", "de": "Turm"}}))
        ]
    )]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    let entities = relayed(&mut scene).await;
    let [entity] = entities.as_slice() else {
        panic!("one entity is relayed, got {entities:?}");
    };
    assert!(entity["speed"].get("observedAt").is_none(), "{entity}");
    pretty_assertions::assert_eq!(entity["name"]["type"], json!("Property"), "{entity}");
}

/// Clause 5.2.12 `throttling`: the slot is claimed only when the copy is ready
/// to send, so a completion that failed before it spent no slot, and the
/// sender's retry is delivered instead of suppressed.
#[tokio::test]
async fn a_failed_completion_keeps_the_throttling_slot() {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"splitEntities": true, "throttling": 10}),
        held: vec![held_vehicle(id.as_str(), &[("name", json!("Roadster"))])],
        registration_failures: 1,
        ..SceneSpec::default()
    })
    .await;
    let data = json!([compact_vehicle(id.as_str(), &[("speed", property(&json!(40)))])]);

    let first = scene.post(&notification(&data)).await;
    pretty_assertions::assert_eq!((first.is_err(), scene.slots_claimed(), scene.delivered().await.is_none()), (true, 0, true));

    scene.post(&notification(&data)).await.expect("the retry is handled");
    pretty_assertions::assert_eq!(ids(&relayed(&mut scene).await), vec![id.as_str()]);
    pretty_assertions::assert_eq!((scene.slots_claimed(), scene.deliveries_succeeded()), (1, 1));
}

/// The stored notification member of a local subscription picking `pick`.
fn picking(pick: &[&str]) -> Value {
    json!({"format": "normalized", "pick": stored_projection(pick)})
}

/// Clause 5.8.6: a relayed entity the local `pick` leaves no member of leaves
/// the copy, and a copy without an entity is not sent: it claims no slot. One
/// the `pick` leaves its `id` is sent by it.
#[tokio::test]
async fn a_relayed_entity_the_pick_leaves_no_member_of_is_not_notified() {
    let fuel = default_iri("fuel");
    let speeding = json!({"speed": property(&json!(40))});
    let fuelled = json!([
        compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", property(&json!(40)))]),
        compact_vehicle("urn:ngsi-ld:Vehicle:2", &[("fuel", property(&json!(9)))])
    ]);
    let unfuelled = json!([compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("speed", speeding["speed"].clone())])]);
    for split in [false, true] {
        for (pick, data, expected) in [
            (vec![fuel], &unfuelled, Vec::new()),
            (vec![fuel], &fuelled, vec![json!({"fuel": property(&json!(9))})]),
            (vec!["id", fuel], &unfuelled, vec![json!({"id": "urn:ngsi-ld:Vehicle:1"})]),
        ] {
            let mut scene = ReassemblyScene::start(SceneSpec {
                subscription_members: json!({"splitEntities": split, "notification": picking(&pick)}),
                ..SceneSpec::default()
            })
            .await;

            scene.post(&notification(data)).await.expect("the notification is handled");

            pretty_assertions::assert_eq!(relayed(&mut scene).await, expected, "{pick:?}, split {split}");
            pretty_assertions::assert_eq!(scene.slots_claimed(), usize::from(!expected.is_empty()), "{pick:?}, split {split}");
        }
    }
}

/// Clause 5.8.6: the deletion a source reports is a member of the copy, that
/// of an attribute under its name and that of an entity as its `deletedAt`.
#[tokio::test]
async fn a_relayed_deletion_is_notified_under_a_pick() {
    let mut deleted = compact_vehicle("urn:ngsi-ld:Vehicle:2", &[]);
    deleted["deletedAt"] = json!("2026-10-06T12:00:00Z");
    let mut scene = ReassemblyScene::start(SceneSpec {
        subscription_members: json!({"notification": picking(&[default_iri("fuel")])}),
        ..SceneSpec::default()
    })
    .await;
    let data = json!([
        compact_vehicle("urn:ngsi-ld:Vehicle:1", &[("fuel", json!("urn:ngsi-ld:null")), ("speed", property(&json!(40)))]),
        deleted
    ]);

    scene.post(&notification(&data)).await.expect("the notification is handled");

    pretty_assertions::assert_eq!(
        relayed(&mut scene).await,
        vec![json!({"fuel": "urn:ngsi-ld:null"}), json!({"deletedAt": "2026-10-06T12:00:00Z"})]
    );
}

/// Clause 5.8.6: "only the Attribute instances are to be included that match
/// the datasetId member in Subscription", whichever holder of a split entity
/// they come from and whatever the copy at the source named.
#[tokio::test]
async fn a_relayed_entity_carries_the_instances_of_the_named_dataset_alone() {
    let id = identifier("urn:ngsi-ld:Vehicle:1");
    let named = |value: i32, dataset: &str| json!({"type": "Property", "value": value, "datasetId": dataset});
    let third = AnsweringSource::start(&identifier("urn:ngsi-ld:ContextSourceRegistration:third")).await;
    third
        .answer(
            &id,
            &compact_vehicle(id.as_str(), &[("temp", json!([property(&json!(21)), named(22, "urn:ngsi-ld:Dataset:a")]))]),
        )
        .await;
    let data = json!([compact_vehicle(
        id.as_str(),
        &[("speed", json!([named(40, "urn:ngsi-ld:Dataset:a"), named(41, "urn:ngsi-ld:Dataset:b")]))]
    )]);
    let speed = named(40, "urn:ngsi-ld:Dataset:a");
    for (split, expected) in [
        (false, compact_vehicle(id.as_str(), &[("speed", speed.clone())])),
        (
            true,
            compact_vehicle(id.as_str(), &[("speed", speed.clone()), ("temp", named(22, "urn:ngsi-ld:Dataset:a"))]),
        ),
    ] {
        let mut scene = ReassemblyScene::start(SceneSpec {
            subscription_members: json!({"splitEntities": split, "datasetId": ["urn:ngsi-ld:Dataset:a"]}),
            held: vec![held_vehicle(id.as_str(), &[("name", json!("Roadster"))])],
            registrations: vec![third.registration()],
            ..SceneSpec::default()
        })
        .await;

        scene.post(&notification(&data)).await.expect("the notification is handled");

        pretty_assertions::assert_eq!(relayed(&mut scene).await, vec![expected], "split {split}");
    }
}
