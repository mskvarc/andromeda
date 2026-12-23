//! What a notification reports of a change beside the entity's state (clause
//! 5.8.6), as the typed walk writes it in every representation.

use crate::{
    notification_entity::{NotificationEntity, StampedInstants},
    notified_changes::{DeletedInstances, HeldAttributes, NotifiedChanges},
    structural_projection::StructuralProjection,
};
use andromeda_http_headers::language::LanguageFilter;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_query::projection::{expanded_projection::ExpandedProjection, expanded_projection_term::ExpandedProjectionTerm};
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use chrono::{TimeZone, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{Array, JsonContainerTrait, JsonValueTrait, Value, json};

/// An entity read from its compact document.
fn entity(document: &Value) -> Entity {
    sonic_rs::from_value(document).expect("an entity")
}

/// `notified` in `format` with `changes` reported beside it.
fn rendered(notified: &Entity, changes: NotifiedChanges<'_>, format: ResponseFormat) -> Value {
    rendered_in(notified, changes, format, None)
}

/// `notified` in `format` with `changes` reported beside it, under the `lang`
/// of the subscription.
fn rendered_in(notified: &Entity, changes: NotifiedChanges<'_>, format: ResponseFormat, lang: Option<&str>) -> Value {
    let stamped = StampedInstants::default();
    let filter = lang.map(|lang| LanguageFilter::parse(lang).expect("a language filter"));
    let written = NotificationEntity::new(notified, &stamped, format)
        .with_changes(changes)
        .with_language(filter.as_ref());
    sonic_rs::to_string(&written)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it")
}

/// Every Attribute an entity held, one instance per family and one of two.
fn every_family() -> Entity {
    entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "scope": "/Madrid",
        "speed": {"type": "Property", "value": 1, "unitCode": "KMH"},
        "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}},
        "parkedIn": {"type": "Relationship", "object": "urn:ngsi-ld:Parking:1"},
        "name": {"type": "LanguageProperty", "languageMap": {"en": "bus"}},
        "labels": [
            {"type": "LanguageProperty", "languageMap": {"en": "a"}},
            {"type": "LanguageProperty", "languageMap": {"en": "b"}, "datasetId": "urn:ngsi-ld:Dataset:b"}
        ],
        "category": {"type": "VocabProperty", "vocab": "commercial"},
        "config": {"type": "JsonProperty", "json": {"id": "1"}},
        "readings": {"type": "ListProperty", "valueList": [1, 2]},
        "rooms": {"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Room:1"}]}
    }))
}

/// An entity deletion under `showChanges` reports every Attribute deleted.
fn entity_deletion(previous: Option<&Entity>) -> NotifiedChanges<'_> {
    NotifiedChanges {
        held: HeldAttributes::Deleted,
        deleted: None,
        previous,
    }
}

/// Clauses 4.5.0, 4.5.18, 4.5.21.2 and 4.5.22.2: every family takes the Null
/// it is deleted by in its own value member, every other member of the
/// instance stays, and the entity's own members are left alone. A
/// `LanguageProperty`, single or an instance of a multi-attribute, takes a
/// language map holding the Null (clause 4.5.18.2).
#[test]
fn an_entity_deletion_nullifies_every_attribute_in_its_own_value_member() {
    let notified = every_family();
    let document = rendered(&notified, entity_deletion(None), ResponseFormat::Normalized);
    assert_eq!(document["speed"], json!({"type": "Property", "value": "urn:ngsi-ld:null", "unitCode": "KMH"}));
    assert_eq!(document["location"]["value"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["parkedIn"]["object"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["name"]["languageMap"], json!({"@none": "urn:ngsi-ld:null"}));
    assert_eq!(document["labels"][0]["languageMap"], json!({"@none": "urn:ngsi-ld:null"}));
    assert_eq!(document["labels"][1]["languageMap"], json!({"@none": "urn:ngsi-ld:null"}));
    assert_eq!(document["category"]["vocab"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["config"]["json"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["readings"], json!({"type": "ListProperty", "valueList": ["urn:ngsi-ld:null"]}));
    assert_eq!(document["rooms"], json!({"type": "ListRelationship", "objectList": ["urn:ngsi-ld:null"]}));
    assert_eq!(document["scope"], json!("/Madrid"));
    assert_eq!(document["type"], json!("Vehicle"));
}

/// Clause 5.8.6 with `showChanges`: each deleted instance carries the value
/// it held as its family's previous member, the multi-attribute's instances
/// each the one of its own `datasetId`.
#[test]
fn an_entity_deletion_reports_the_previous_value_of_every_instance() {
    let notified = every_family();
    let document = rendered(&notified, entity_deletion(Some(&notified)), ResponseFormat::Normalized);
    assert_eq!(document["speed"]["previousValue"], json!(1));
    assert_eq!(document["parkedIn"]["previousObject"], json!("urn:ngsi-ld:Parking:1"));
    assert_eq!(document["labels"][1]["previousLanguageMap"], json!({"en": "b"}));
    assert_eq!(document["readings"]["previousValueList"], json!([1, 2]));
    assert_eq!(document["rooms"]["previousObjectList"], json!([{"object": "urn:ngsi-ld:Room:1"}]));
    assert!(document["rooms"].get("previousObject").is_none(), "clause 4.5.22.2 prohibits previousObject");
}

/// Clause 5.8.6 with `showChanges` at 50,000 instances: every instance
/// carries the previous value of its own `datasetId`. Results only, no
/// elapsed time.
#[test]
fn every_instance_of_fifty_thousand_carries_its_own_previous_value() {
    let instances: Vec<Value> = (0..50_000)
        .map(|index| json!({"type": "Property", "value": index, "datasetId": format!("urn:ngsi-ld:Dataset:{index}")}))
        .collect();
    let notified = entity(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": instances}));
    let document = rendered(&notified, entity_deletion(Some(&notified)), ResponseFormat::Normalized);
    let speed = document["speed"].as_array().expect("every instance is reported");
    assert_eq!(speed.len(), 50_000);
    for (index, instance) in speed.iter().enumerate() {
        assert_eq!(instance["datasetId"], json!(format!("urn:ngsi-ld:Dataset:{index}")));
        assert_eq!(instance["previousValue"], json!(index));
    }
}

/// Clause 4.5.4 at 50,000 instances: the simplified `dataset` map holds every
/// instance under its own `datasetId`. Results only, no elapsed time.
#[test]
fn a_dataset_map_of_fifty_thousand_instances_holds_every_instance() {
    let instances: Vec<Value> = (0..50_000)
        .map(|index| json!({"type": "Property", "value": index, "datasetId": format!("urn:ngsi-ld:Dataset:{index}")}))
        .collect();
    let notified = entity(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle", "speed": instances}));
    let stamped = StampedInstants::default();
    let document = sonic_rs::to_string(&NotificationEntity::new(&notified, &stamped, ResponseFormat::Simplified))
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it");
    let dataset = document["speed"]["dataset"].as_object().expect("a dataset map");
    assert_eq!(dataset.len(), 50_000);
    for index in 0..50_000 {
        assert_eq!(dataset[&format!("urn:ngsi-ld:Dataset:{index}")], json!(index));
    }
}

/// Clause 4.5.4: a `datasetId` the held and the deleted instances both name is
/// one key of the `dataset` map, holding the instance reported last.
#[test]
fn a_dataset_id_held_and_deleted_keeps_the_deleted_instance_in_the_dataset_map() {
    let notified = entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": [
            {"type": "Property", "value": 1, "datasetId": "urn:ngsi-ld:Dataset:a"},
            {"type": "Property", "value": 2, "datasetId": "urn:ngsi-ld:Dataset:b"}
        ]
    }));
    let deleted = entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": {"type": "Property", "value": 3, "datasetId": "urn:ngsi-ld:Dataset:a"}
    }));
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: Some(DeletedInstances {
            instances: &deleted,
            deleted_at: None,
        }),
        previous: None,
    };
    let document = rendered(&notified, changes, ResponseFormat::Simplified);
    assert_eq!(
        document["speed"],
        json!({"dataset": {"urn:ngsi-ld:Dataset:a": "urn:ngsi-ld:null", "urn:ngsi-ld:Dataset:b": 2}})
    );
}

/// Clause 4.5.4: a deleted instance's simplified value is the Null, kept in
/// the one member the language, vocabulary and JSON families keep.
#[test]
fn an_entity_deletion_simplifies_to_the_nulls() {
    let notified = every_family();
    let document = rendered(&notified, entity_deletion(Some(&notified)), ResponseFormat::Simplified);
    assert_eq!(document["speed"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["location"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["parkedIn"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["name"], json!({"languageMap": {"@none": "urn:ngsi-ld:null"}}));
    assert_eq!(
        document["labels"],
        json!({"dataset": {"@none": {"languageMap": {"@none": "urn:ngsi-ld:null"}}, "urn:ngsi-ld:Dataset:b": {"languageMap": {"@none": "urn:ngsi-ld:null"}}}})
    );
    assert_eq!(document["category"], json!({"vocab": "urn:ngsi-ld:null"}));
    assert_eq!(document["config"], json!({"json": "urn:ngsi-ld:null"}));
    assert_eq!(document["readings"], json!(["urn:ngsi-ld:null"]));
    assert_eq!(document["rooms"], json!(["urn:ngsi-ld:null"]));
}

/// Clause 4.5.2.3: a deleted Property that carries nothing else is the bare
/// Null in the concise representation; one carrying more keeps its object.
#[test]
fn a_concise_deletion_collapses_only_a_bare_property() {
    let notified = every_family();
    let document = rendered(&notified, entity_deletion(None), ResponseFormat::Concise);
    assert_eq!(document["location"], json!("urn:ngsi-ld:null"));
    assert_eq!(document["speed"], json!({"value": "urn:ngsi-ld:null", "unitCode": "KMH"}));
    assert_eq!(document["parkedIn"], json!({"object": "urn:ngsi-ld:null"}));
    assert_eq!(document["name"], json!({"languageMap": {"@none": "urn:ngsi-ld:null"}}));
}

/// Clause 5.8.6 with clause 5.5.11.0: one change that deleted two instances of
/// one attribute and the whole of another reports all three, nullified and
/// stamped with `deletedAt`, after the instances still held.
#[test]
fn every_instance_one_change_deleted_is_reported_after_the_held_ones() {
    let notified = entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": {"type": "Property", "value": 3, "datasetId": "urn:ngsi-ld:Dataset:b"}
    }));
    let deleted = entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": 1}, {"type": "Property", "value": 2, "datasetId": "urn:ngsi-ld:Dataset:a"}],
        "name": {"type": "Property", "value": "bus"}
    }));
    let deleted_at = Utc.with_ymd_and_hms(2024, 6, 15, 12, 30, 0).single().expect("valid instant");
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: Some(DeletedInstances {
            instances: &deleted,
            deleted_at: Some(deleted_at),
        }),
        previous: None,
    };
    let document = rendered(&notified, changes, ResponseFormat::Normalized);
    assert_eq!(document["speed"].as_array().map(Array::len), Some(3), "{document}");
    assert_eq!(
        document["speed"][0],
        json!({"type": "Property", "value": 3, "datasetId": "urn:ngsi-ld:Dataset:b"})
    );
    assert_eq!(
        document["speed"][1],
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2024-06-15T12:30:00Z"})
    );
    assert_eq!(document["speed"][2]["datasetId"], json!("urn:ngsi-ld:Dataset:a"));
    assert_eq!(document["speed"][2]["value"], json!("urn:ngsi-ld:null"));
    assert_eq!(
        document["name"],
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "deletedAt": "2024-06-15T12:30:00Z"})
    );
}

/// The previous rendering holds only what the change touched, so the
/// instance of an untouched dataset gains no previous member.
#[test]
fn show_changes_marks_only_the_instances_the_change_touched() {
    let notified = entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": [
            {"type": "Property", "value": 10},
            {"type": "Property", "value": 20, "datasetId": "urn:ngsi-ld:Dataset:a"},
            {"type": "Property", "value": 30, "datasetId": "urn:ngsi-ld:Dataset:b"}
        ],
        "brand": {"type": "Property", "value": "x"}
    }));
    let previous = entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": [{"type": "Property", "value": 1}, {"type": "Property", "value": 3, "datasetId": "urn:ngsi-ld:Dataset:b"}]
    }));
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: None,
        previous: Some(&previous),
    };
    let document = rendered(&notified, changes, ResponseFormat::Normalized);
    assert_eq!(document["speed"][0]["previousValue"], json!(1));
    assert!(document["speed"][1].get("previousValue").is_none(), "{document}");
    assert_eq!(document["speed"][2]["previousValue"], json!(3));
    assert!(document["brand"].get("previousValue").is_none(), "{document}");
}

/// Clause 5.6.19 lets a change replace an attribute's family, and each family
/// prohibits the others' previous members (clauses 4.5.2.2 and 4.5.21.2): a
/// previous value spelled in another family's member is not reported.
#[test]
fn a_previous_value_of_another_family_is_not_reported() {
    let notified = entity(&json!({"id": "urn:ngsi-ld:A:1", "type": "A", "readings": {"type": "ListProperty", "valueList": [3, 4]}}));
    let previous = entity(&json!({"id": "urn:ngsi-ld:A:1", "type": "A", "readings": {"type": "Property", "value": 1}}));
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: None,
        previous: Some(&previous),
    };
    let document = rendered(&notified, changes, ResponseFormat::Normalized);
    assert_eq!(document["readings"], json!({"type": "ListProperty", "valueList": [3, 4]}));
}

/// Clause 4.5.22.2: `previousObjectList` has the representation of
/// `objectList`, so the concise representation writes bare URIs for both.
#[test]
fn a_concise_previous_object_list_holds_bare_uris() {
    let notified = entity(&json!({"id": "urn:ngsi-ld:A:1", "type": "A", "rooms": {"type": "ListRelationship", "objectList": ["urn:ngsi-ld:Room:3"]}}));
    let previous = entity(
        &json!({"id": "urn:ngsi-ld:A:1", "type": "A", "rooms": {"type": "ListRelationship", "objectList": ["urn:ngsi-ld:Room:1", "urn:ngsi-ld:Room:2"]}}),
    );
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: None,
        previous: Some(&previous),
    };
    let document = rendered(&notified, changes, ResponseFormat::Concise);
    assert_eq!(
        document["rooms"],
        json!({"objectList": ["urn:ngsi-ld:Room:3"], "previousObjectList": ["urn:ngsi-ld:Room:1", "urn:ngsi-ld:Room:2"]})
    );
}

/// Clause 4.5.2.3: a concise instance names its family in `type` when its
/// typeless object would be read back as another family. The Null in a
/// `GeoProperty`'s `value` is no geometry, so a deleted `GeoProperty` that
/// carries more than its value keeps its `type`, where a deleted Property
/// does not need one.
#[test]
fn a_concise_deleted_geo_property_carrying_more_than_its_value_keeps_its_type() {
    let notified = entity(&json!({
        "id": "urn:ngsi-ld:A:1",
        "type": "A",
        "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "datasetId": "urn:ngsi-ld:Dataset:gps"},
        "speed": {"type": "Property", "value": 1, "datasetId": "urn:ngsi-ld:Dataset:gps"}
    }));
    let document = rendered(&notified, entity_deletion(None), ResponseFormat::Concise);
    assert_eq!(
        document["location"],
        json!({"type": "GeoProperty", "value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"})
    );
    assert_eq!(document["speed"], json!({"value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"}));
}

/// Clause 5.8.6 provides the `datasetId` of a deleted attribute, and clause
/// 4.5.4 writes one only in the `dataset` map: a deleted single instance of a
/// non-default `datasetId` is the map holding it alone, where the default
/// instance stays the bare Null and a held instance its bare value.
#[test]
fn a_simplified_deleted_single_instance_of_a_dataset_keeps_its_dataset_id() {
    let notified = entity(&json!({
        "id": "urn:ngsi-ld:A:1",
        "type": "A",
        "speed": {"type": "Property", "value": 1, "datasetId": "urn:ngsi-ld:Dataset:gps"},
        "name": {"type": "LanguageProperty", "languageMap": {"en": "bus"}, "datasetId": "urn:ngsi-ld:Dataset:gps"},
        "rooms": {"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Room:1"}], "datasetId": "urn:ngsi-ld:Dataset:gps"},
        "colour": {"type": "Property", "value": "red"}
    }));
    let deleted = rendered(&notified, entity_deletion(None), ResponseFormat::Simplified);
    assert_eq!(deleted["speed"], json!({"dataset": {"urn:ngsi-ld:Dataset:gps": "urn:ngsi-ld:null"}}));
    assert_eq!(
        deleted["name"],
        json!({"dataset": {"urn:ngsi-ld:Dataset:gps": {"languageMap": {"@none": "urn:ngsi-ld:null"}}}})
    );
    assert_eq!(deleted["rooms"], json!({"dataset": {"urn:ngsi-ld:Dataset:gps": ["urn:ngsi-ld:null"]}}));
    assert_eq!(deleted["colour"], json!("urn:ngsi-ld:null"));
    let stamped = StampedInstants::default();
    let held = NotificationEntity::new(&notified, &stamped, ResponseFormat::Simplified);
    assert_eq!(
        sonic_rs::to_string(&held)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the walk writes it")["speed"],
        json!(1)
    );
}

/// A relayed deletion holds its family's Null as its value: written in the
/// simplified representation it names its `datasetId` as a reported deletion
/// does, and in the concise one a `GeoProperty` keeps its `type`.
#[test]
fn a_held_deletion_of_a_dataset_is_written_as_a_reported_one() {
    let relayed = entity(&json!({
        "id": "urn:ngsi-ld:A:1",
        "type": "A",
        "speed": {"type": "Property", "value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"},
        "location": {"type": "GeoProperty", "value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"}
    }));
    let projection = ExpandedProjection::default();
    let written = |format| {
        sonic_rs::to_string(&NotificationEntity::relayed(&relayed, format, StructuralProjection::from(&projection), None))
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the walk writes it")
    };
    let simplified = written(ResponseFormat::Simplified);
    assert_eq!(simplified["speed"], json!({"dataset": {"urn:ngsi-ld:Dataset:gps": "urn:ngsi-ld:null"}}));
    assert_eq!(simplified["location"], json!({"dataset": {"urn:ngsi-ld:Dataset:gps": "urn:ngsi-ld:null"}}));
    let concise = written(ResponseFormat::Concise);
    assert_eq!(
        concise["location"],
        json!({"type": "GeoProperty", "value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"})
    );
    assert_eq!(concise["speed"], json!({"value": "urn:ngsi-ld:null", "datasetId": "urn:ngsi-ld:Dataset:gps"}));
}

/// A member written concisely is the family it abbreviates, and is reported
/// deleted in that family's value member, in the representation asked for.
#[test]
fn a_concise_member_is_nullified_in_the_value_member_of_its_family() {
    let notified = entity(&json!({"id": "urn:ngsi-ld:A:1", "type": "A", "conciseLink": {"object": "urn:ngsi-ld:B:1"}}));
    let document = rendered(&notified, entity_deletion(None), ResponseFormat::Normalized);
    assert_eq!(document["conciseLink"], json!({"type": "Relationship", "object": "urn:ngsi-ld:null"}));
}

/// Clause 5.8.6: a member reported deleted by the bare NGSI-LD Null is
/// written as that Null in every representation.
#[test]
fn a_member_reported_by_the_bare_null_is_written_bare() {
    let notified = entity(&json!({"id": "urn:ngsi-ld:A:1", "type": "A", "owner": "urn:ngsi-ld:null"}));
    for format in [ResponseFormat::Normalized, ResponseFormat::Concise, ResponseFormat::Simplified] {
        let document = rendered(&notified, entity_deletion(None), format);
        assert_eq!(document["owner"], json!("urn:ngsi-ld:null"), "{format:?}");
    }
}

/// Clause 5.8.6 applies `pick` to each notified entity, so `id` and `type` go
/// unless the list names them.
#[test]
fn a_pick_naming_an_attribute_or_scope_leaves_the_id_and_type_out() {
    let notified = every_family();
    let stamped = StampedInstants::default();
    let written = |pick: Vec<ExpandedProjectionTerm>| {
        let projection = ExpandedProjection { pick, omit: Vec::new() };
        let entity = NotificationEntity::new(&notified, &stamped, ResponseFormat::Normalized).with_projection(StructuralProjection::from(&projection));
        sonic_rs::to_string(&entity)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the walk writes it")
    };
    let scope_only = written(vec![ExpandedProjectionTerm::Scope]);
    assert!(scope_only.get("id").is_none() && scope_only.get("type").is_none(), "{scope_only}");
    assert_eq!(scope_only["scope"], json!("/Madrid"));
    let id_only = written(vec![ExpandedProjectionTerm::Id]);
    assert_eq!(id_only["id"], json!("urn:ngsi-ld:Vehicle:1"));
    assert!(id_only.get("type").is_none(), "{id_only}");
    let id_and_type = written(vec![ExpandedProjectionTerm::Id, ExpandedProjectionTerm::Type]);
    assert_eq!(id_and_type["id"], json!("urn:ngsi-ld:Vehicle:1"));
    assert!(id_and_type.get("type").is_some(), "{id_and_type}");
}

/// What a change to `after` from `before` reports of the attribute `name` under
/// `lang` with `showChanges`.
fn changed_in(lang: &str, before: &Value, after: &Value) -> Value {
    let sign = |label: &Value| entity(&json!({"id": "urn:ngsi-ld:Sign:1", "type": "Sign", "label": label}));
    let previous = sign(before);
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: None,
        previous: Some(&previous),
    };
    rendered_in(&sign(after), changes, ResponseFormat::Normalized, Some(lang))["label"].clone()
}

/// Clause 5.8.6 sets the `languageMap` of a deleted `LanguageProperty` to the
/// Null under `@none`, which clause 4.15 converts to a Property holding the
/// Null: the text it had is its `previousValue`, never its value.
#[test]
fn a_deleted_language_property_is_a_property_holding_the_null_under_lang() {
    let notified = every_family();
    let written = |changes, format| rendered_in(&notified, changes, format, Some("en"));
    let document = written(entity_deletion(None), ResponseFormat::Normalized);
    assert_eq!(document["name"], json!({"type": "Property", "value": "urn:ngsi-ld:null", "lang": "@none"}));
    assert_eq!(
        document["labels"][1],
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "lang": "@none", "datasetId": "urn:ngsi-ld:Dataset:b"})
    );
    let document = written(entity_deletion(Some(&notified)), ResponseFormat::Concise);
    assert_eq!(document["name"], json!({"value": "urn:ngsi-ld:null", "lang": "@none", "previousValue": "bus"}));
    assert_eq!(document["labels"][1]["previousValue"], json!("b"));
    let document = written(entity_deletion(None), ResponseFormat::Simplified);
    assert_eq!(document["name"], json!("urn:ngsi-ld:null"));
    assert_eq!(
        document["labels"]["dataset"],
        json!({"@none": "urn:ngsi-ld:null", "urn:ngsi-ld:Dataset:b": "urn:ngsi-ld:null"})
    );
}

/// A deleted instance is stamped with the instant of its deletion under `lang`
/// as it is without (clause 4.8).
#[test]
fn a_deleted_language_instance_keeps_its_deletion_instant_under_lang() {
    let held = entity(&json!({"id": "urn:ngsi-ld:Vehicle:1", "type": "Vehicle"}));
    let deleted = every_family();
    let deleted_at = Utc.with_ymd_and_hms(2025, 1, 2, 0, 0, 0).single();
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: Some(DeletedInstances {
            instances: &deleted,
            deleted_at,
        }),
        previous: None,
    };
    assert_eq!(
        rendered_in(&held, changes, ResponseFormat::Normalized, Some("en"))["name"],
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "lang": "@none", "deletedAt": "2025-01-02T00:00:00Z"})
    );
}

/// Table 5.2.14.1-1 gives the previous value of every modified Attribute, and
/// the previous value of a converted `LanguageProperty` is the text the same
/// filter gave before the change: in another language when only one of the two
/// maps holds the preferred one.
#[test]
fn a_changed_language_property_holds_the_text_it_was_answered_with_before() {
    let map = |map: Value| json!({"type": "LanguageProperty", "languageMap": map});
    let answered = |value: &str, lang: &str, previous: &str| json!({"type": "Property", "value": value, "lang": lang, "previousValue": previous});
    let (both, english) = (map(json!({"en": "north", "nl": "noord"})), map(json!({"en": "south"})));
    let renamed = map(json!({"en": "north", "nl": "noordzijde"}));
    assert_eq!(changed_in("nl", &both, &renamed), answered("noordzijde", "nl", "noord"));
    assert_eq!(changed_in("nl", &english, &both), answered("noord", "nl", "south"));
    assert_eq!(changed_in("nl", &both, &english), answered("south", "en", "noord"));
}

/// Clause 5.6.19 lets a change replace the family of an Attribute. Under `lang`
/// a Property and a `LanguageProperty` are both answered as Properties, so each
/// is the previous value of the other; a Relationship is of neither.
#[test]
fn a_property_and_a_converted_language_property_are_each_others_previous_value() {
    let labelled = json!({"type": "LanguageProperty", "languageMap": {"en": "north", "nl": "noord"}});
    let plain = json!({"type": "Property", "value": "N"});
    let target = json!({"type": "Relationship", "object": "urn:ngsi-ld:Label:1"});
    assert_eq!(
        changed_in("nl", &plain, &labelled),
        json!({"type": "Property", "value": "noord", "lang": "nl", "previousValue": "N"})
    );
    assert_eq!(
        changed_in("nl", &labelled, &plain),
        json!({"type": "Property", "value": "N", "previousValue": "noord"})
    );
    assert_eq!(
        changed_in("nl", &target, &labelled),
        json!({"type": "Property", "value": "noord", "lang": "nl"})
    );
    assert_eq!(changed_in("nl", &labelled, &target), target);
}

/// A relayed instance carries its own `previousLanguageMap` (clause 4.5.18.2),
/// which is converted as a reported one is.
#[test]
fn a_carried_previous_language_map_is_converted_under_lang() {
    let relayed = entity(&json!({"id": "urn:ngsi-ld:Sign:1", "type": "Sign", "label": {
        "type": "LanguageProperty",
        "languageMap": {"@none": "urn:ngsi-ld:null"},
        "previousLanguageMap": {"en": "north", "nl": "noord"},
        "deletedAt": "2025-01-02T00:00:00Z"
    }}));
    let changes = NotifiedChanges {
        held: HeldAttributes::Current,
        deleted: None,
        previous: None,
    };
    assert_eq!(
        rendered_in(&relayed, changes, ResponseFormat::Normalized, Some("nl"))["label"],
        json!({"type": "Property", "value": "urn:ngsi-ld:null", "lang": "@none", "previousValue": "noord", "deletedAt": "2025-01-02T00:00:00Z"})
    );
}
