//! What a notified entity is written as for each kind of change (clause
//! 5.8.6), every part of it by the typed walk.

use crate::processor::payload::notified_entity::{DeletedRendering, NotifiedEntity, WrittenShape};
use andromeda_linked_retrieval::{
    graph::{LinkedGraph, RootEdges},
    join::RetrievingJoin,
    narrowing::{list::ListInForce, member::MemberRule},
    plan::JoinPlan,
    typed::TypedEntities,
};
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_query::projection::{attribute_iri_index::AttributeIriIndex, expanded_projection::ExpandedProjection};
use andromeda_ngsi_ld_render::{notification_entity::StampedInstants, notified_changes::HeldAttributes, structural_projection::StructuralProjection};
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use chrono::{TimeZone, Utc};
use pretty_assertions::assert_eq;
use sonic_rs::{Value, json};
use std::{collections::HashSet, num::NonZeroU32, slice::from_ref, sync::Arc};

/// An entity read from its compact document.
fn entity(document: &Value) -> Entity {
    sonic_rs::from_str(&document.to_string()).expect("the entity decodes")
}

/// The projection that narrows nothing.
fn whole() -> ExpandedProjection {
    ExpandedProjection {
        pick: Vec::new(),
        omit: Vec::new(),
    }
}

/// A notified entity whose state is all the notification reports.
fn current(entity: Entity) -> NotifiedEntity {
    NotifiedEntity {
        entity: Arc::new(entity),
        stamped: StampedInstants::default(),
        held: HeldAttributes::Current,
        deleted: None,
        previous: None,
    }
}

/// The shape a subscription naming no `ngsildConformance` writes in.
const fn shape<'a>(format: ResponseFormat) -> WrittenShape<'a> {
    WrittenShape {
        format,
        fallback: None,
        language: None,
    }
}

/// `entity` as a notification reporting nothing beyond its state writes it.
fn written(entity: Entity, format: ResponseFormat) -> Value {
    let projection = whole();
    let current = current(entity);
    sonic_rs::to_string(&current.notified(shape(format), None, StructuralProjection::from(&projection)))
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it")
}

/// A Vehicle with a speed and a Relationship.
fn vehicle() -> Entity {
    entity(&json!({
        "id": "urn:ngsi-ld:Vehicle:1",
        "type": "Vehicle",
        "speed": {"type": "Property", "value": 80},
        "parkedIn": {"type": "Relationship", "object": "urn:ngsi-ld:Parking:a%2Fb"}
    }))
}

/// A notification that reports nothing beyond the entity's state writes the
/// entity as a query response does.
#[test]
fn a_current_entity_is_written_as_it_stands() {
    let projection = whole();
    let rendered = sonic_rs::to_string(&current(vehicle()).notified(shape(ResponseFormat::Normalized), None, StructuralProjection::from(&projection)))
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it");
    assert_eq!(rendered["speed"], json!({"type": "Property", "value": 80}));
    assert_eq!(rendered["parkedIn"]["object"], json!("urn:ngsi-ld:Parking:a%2Fb"));
}

/// An entity deletion under `showChanges` writes every Attribute deleted,
/// with its previous value, and the deletion instant on the entity.
#[test]
fn an_entity_deletion_reports_every_attribute_deleted_with_its_previous_value() {
    let previous = Arc::new(vehicle());
    let deleted_at = Utc.with_ymd_and_hms(2024, 6, 15, 12, 30, 0).single().expect("valid instant");
    let notified = NotifiedEntity {
        entity: Arc::clone(&previous),
        stamped: StampedInstants {
            deleted_at: Some(deleted_at),
            ..StampedInstants::default()
        },
        held: HeldAttributes::Deleted,
        deleted: None,
        previous: Some(previous),
    };
    let projection = whole();
    let rendered = sonic_rs::to_string(&notified.notified(shape(ResponseFormat::Normalized), None, StructuralProjection::from(&projection)))
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it");
    assert_eq!(rendered["deletedAt"], json!("2024-06-15T12:30:00Z"));
    assert_eq!(rendered["speed"], json!({"type": "Property", "value": "urn:ngsi-ld:null", "previousValue": 80}));
    assert_eq!(
        rendered["parkedIn"],
        json!({"type": "Relationship", "object": "urn:ngsi-ld:null", "previousObject": "urn:ngsi-ld:Parking:a%2Fb"})
    );
}

/// The instances a change deleted are written beside the ones the entity
/// still holds.
#[test]
fn deleted_instances_join_the_held_ones() {
    let mut notified = current(vehicle());
    notified.deleted = Some(DeletedRendering {
        instances: Arc::new(entity(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": {"type": "Property", "value": 70, "datasetId": "urn:ngsi-ld:Dataset:old"}
        }))),
        deleted_at: None,
    });
    let projection = whole();
    let rendered = sonic_rs::to_string(&notified.notified(shape(ResponseFormat::Simplified), None, StructuralProjection::from(&projection)))
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the walk writes it");
    assert_eq!(
        rendered["speed"],
        json!({"dataset": {"@none": 80, "urn:ngsi-ld:Dataset:old": "urn:ngsi-ld:null"}})
    );
}

/// Clause 4.5.23.2: an inline join nests the Linked Entity under the
/// Relationship naming it, in the notification's format.
#[test]
fn an_inline_join_nests_the_linked_entity() {
    let notified = current(vehicle());
    let RootEdges { ids, edges } = RootEdges::of::<TypedEntities>(from_ref(&*notified.entity));
    let graph = LinkedGraph {
        roots: ids,
        nodes: [(
            "urn:ngsi-ld:Parking:a%2Fb".parse().expect("an identifier"),
            entity(&json!({"id": "urn:ngsi-ld:Parking:a%2Fb", "type": "Parking", "free": {"type": "Property", "value": 3}})),
        )]
        .into_iter()
        .collect(),
        held_elsewhere: HashSet::new(),
        edges,
        failures: Vec::new(),
        depth: NonZeroU32::MIN,
    };
    let index = AttributeIriIndex::default();
    let plan = JoinPlan::<TypedEntities>::new(RetrievingJoin::Inline, &graph, MemberRule::new(ListInForce::Unrestricted, &index));
    let JoinPlan::Inline(inline) = &plan else {
        panic!("an inline join plans inline");
    };
    let projection = whole();
    let rendered = sonic_rs::to_string(&notified.notified(
        shape(ResponseFormat::Simplified),
        Some(inline.cursor()),
        StructuralProjection::from(&projection),
    ))
    .and_then(|text| sonic_rs::from_str::<Value>(&text))
    .expect("the walk writes it");
    assert_eq!(rendered["parkedIn"], json!({"id": "urn:ngsi-ld:Parking:a%2Fb", "type": "Parking", "free": 3}));
}

/// A Linked Entity a source answered with already nested is written in the
/// notification's format, and an entity typed like a Relationship family is
/// an entity like any other.
#[test]
fn a_carried_linked_entity_and_a_family_named_type_are_written_by_the_walk() {
    let typed_like_a_family = entity(&json!({"id": "urn:ngsi-ld:Link:1", "type": "Relationship"}));
    let rendered = written(typed_like_a_family, ResponseFormat::Normalized);
    assert_eq!(rendered, json!({"id": "urn:ngsi-ld:Link:1", "type": "Relationship"}));

    let carrying = entity(&json!({
        "id": "urn:ngsi-ld:Link:2", "type": "A",
        "rel": {"type": "Relationship", "object": "urn:ngsi-ld:B:1", "entity": {"id": "urn:ngsi-ld:B:1", "type": "B", "name": {"type": "Property", "value": "b"}}}
    }));
    let simplified = written(carrying, ResponseFormat::Simplified);
    assert_eq!(
        simplified,
        json!({"id": "urn:ngsi-ld:Link:2", "type": "A", "rel": {"id": "urn:ngsi-ld:B:1", "type": "B", "name": "b"}})
    );
}

/// RFC 3986 section 6.2.2.2: a percent-encoded reserved character is not
/// equivalent to the character, so a notification names the target the
/// Relationship was written with, in every format.
#[test]
fn a_percent_encoded_target_is_notified_as_written() {
    let encoded = || {
        entity(&json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "parkedIn": {"type": "Relationship", "object": "urn:ngsi-ld%3ABuilding%3A1"}
        }))
    };
    assert_eq!(
        written(encoded(), ResponseFormat::Normalized)["parkedIn"]["object"],
        json!("urn:ngsi-ld%3ABuilding%3A1")
    );
    assert_eq!(written(encoded(), ResponseFormat::Simplified)["parkedIn"], json!("urn:ngsi-ld%3ABuilding%3A1"));
}
