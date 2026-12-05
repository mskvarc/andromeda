//! An entity a peer sent, holding a member under a term that redefines its
//! core term, reads as the same entity holding the member under the core term:
//! a previous member is taken out of the processor's expansion of the entity,
//! and a Linked Entity is read as the core member is once the processor shows
//! its term makes it node objects.

use crate::{entity_expansion::EntityExpansion, error::ExpansionError, received_state::ReceivedRefusal};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_entity::refusal::EntityRefusal;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{entity::Entity, node_refusal::RefusedMember};
use serde_json::{Value, json, value::RawValue};

/// The IRI the core term `term` stands for.
fn ngsi(term: &str) -> String {
    format!("https://uri.etsi.org/ngsi-ld/{term}")
}

/// The expansion under `context`, the Core @context appended.
async fn expansion<'e>(engine: &'e JsonLdEngine, context: &Value) -> EntityExpansion<'e> {
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    EntityExpansion::prepare(engine, &spec).await.expect("the context processes")
}

/// `body` read as the compact model under the terms of `expansion`, as an
/// entity a peer sent is read.
fn entity(expansion: &EntityExpansion<'_>, body: &Value) -> Entity {
    let text = RawValue::from_string(body.to_string()).expect("the body is JSON");
    Entity::from_node(expansion.context().reading().read(JsonPiece::new(&text))).expect("the body reads")
}

/// Table 5.2.14-1 `showChanges`: a previous member written under a term that
/// redefines it is the value of the instance before the change, as the
/// processor expands it, beside the instance's own members.
#[tokio::test]
async fn a_previous_member_under_a_redefining_term_is_notified_as_the_instance_before_the_change() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let core = expansion(&engine, &json!({})).await;
    for (term, held, as_core) in [
        (
            json!({"@id": ngsi("hasPreviousValue"), "@type": "@json"}),
            json!({"type": "Property", "value": 5, "pv": [1], "datasetId": "urn:ngsi-ld:Dataset:d", "observedAt": "2020-01-01T00:00:00Z"}),
            json!({"type": "Property", "value": 5, "previousValue": {"@value": [1], "@type": "@json"}, "datasetId": "urn:ngsi-ld:Dataset:d", "observedAt": "2020-01-01T00:00:00Z"}),
        ),
        (
            json!({"@id": ngsi("hasPreviousValue"), "@language": "fr"}),
            json!({"type": "Property", "value": "salut", "pv": "bonjour"}),
            json!({"type": "Property", "value": "salut", "previousValue": {"@value": "bonjour", "@language": "fr"}}),
        ),
    ] {
        let aliasing = expansion(&engine, &json!({"pv": term})).await;
        let body = |attribute: &Value| json!({"id": "urn:ngsi-ld:Thing:n", "type": "Thing", "a": attribute, "b": {"type": "Property", "value": 1, "previousValue": 0}});
        let notified = aliasing.notified(entity(&aliasing, &body(&held))).await.expect("the notification reads");
        let expected = core.notified(entity(&core, &body(&as_core))).await.expect("the notification reads");
        assert!(expected.previous.is_some(), "{expected:?}");
        pretty_assertions::assert_eq!(notified, expected, "{term}");
    }
}

/// A term that means what the core term `core` means and redefines it all the
/// same: the core definition with a property-scoped context that is empty.
fn redefining(core: &Value) -> Value {
    let mut definition = core.clone();
    definition["@context"] = json!({});
    definition
}

/// Table 5.2.14-1 `showChanges`: the instance before the change keeps the
/// instance's own members, a `datasetId`, `observedAt` or `unitCode` written
/// under a term that redefines it included, so the previous instance stays in
/// the dataset it was notified in.
#[tokio::test]
async fn a_previous_instance_keeps_its_own_members_written_under_a_redefining_term() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let core = expansion(&engine, &json!({})).await;
    for (core_key, definition, value) in [
        ("datasetId", json!({"@id": ngsi("datasetId"), "@type": "@id"}), json!("urn:ngsi-ld:Dataset:d")),
        (
            "observedAt",
            json!({"@id": ngsi("observedAt"), "@type": ngsi("DateTime")}),
            json!("2020-01-01T00:00:00Z"),
        ),
        ("unitCode", json!({"@id": ngsi("unitCode")}), json!("CEL")),
    ] {
        let aliasing = expansion(&engine, &json!({"own": redefining(&definition)})).await;
        let body = |key: &str| json!({"id": "urn:ngsi-ld:Thing:n", "type": "Thing", "a": {"type": "Property", "value": 5, "previousValue": 4, key: value}});
        let notified = aliasing.notified(entity(&aliasing, &body("own"))).await.expect("the notification reads");
        let expected = core.notified(entity(&core, &body(core_key))).await.expect("the notification reads");
        assert!(expected.previous.is_some(), "{expected:?}");
        pretty_assertions::assert_eq!(notified, expected, "{core_key}");
    }
}

/// A `GeoProperty` written at the entity level under a term that redefines
/// `location` carries its previous value as the one written under `location`
/// does.
#[tokio::test]
async fn an_entity_level_geo_property_under_a_redefining_term_reports_its_previous_value() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let core = expansion(&engine, &json!({})).await;
    let aliasing = expansion(&engine, &json!({"loc": redefining(&json!({"@id": ngsi("location")}))})).await;
    let instance = json!({
        "type": "GeoProperty",
        "value": {"type": "Point", "coordinates": [1, 2]},
        "previousValue": {"type": "Point", "coordinates": [0, 0]}
    });
    let body = |key: &str| json!({"id": "urn:ngsi-ld:Thing:n", "type": "Thing", key: instance});
    let notified = aliasing.notified(entity(&aliasing, &body("loc"))).await.expect("the notification reads");
    let expected = core.notified(entity(&core, &body("location"))).await.expect("the notification reads");
    assert!(expected.previous.is_some(), "{expected:?}");
    pretty_assertions::assert_eq!(notified, expected);
}

/// Clause 4.5.23: a Linked Entity a peer nests under `entity` or `entityList`
/// written under a term that redefines it is read beside the entity as one
/// nested under the core term is, the concise representation (clause
/// 4.5.2.3) included, once its term makes it node objects.
#[tokio::test]
async fn a_linked_entity_under_a_redefining_term_is_read_beside_the_entity() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let core = expansion(&engine, &json!({})).await;
    let linked = json!({
        "id": "urn:ngsi-ld:Building:b",
        "type": "Building",
        "createdAt": "2020-01-01T00:00:00Z",
        "name": {"type": "Property", "value": "B"}
    });
    let concise = json!({"id": "urn:ngsi-ld:Building:b", "type": "Building", "name": "B", "owner": {"object": "urn:ngsi-ld:Person:p"}});
    let other = json!({"id": "urn:ngsi-ld:Building:c", "type": "Building", "name": {"type": "Property", "value": "C"}});
    for (term, held, as_core) in [
        (
            json!({"@id": ngsi("entity"), "@type": "@id"}),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "ent": linked}),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "entity": linked}),
        ),
        (
            json!({"@id": ngsi("entityList"), "@container": "@set"}),
            json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Building:b"}], "ent": [linked]}),
            json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Building:b"}], "entityList": [linked]}),
        ),
        (
            redefining(&json!({"@id": ngsi("entity")})),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "ent": concise}),
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "entity": concise}),
        ),
        (
            redefining(&json!({"@id": ngsi("entityList"), "@container": "@list"})),
            json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Building:b"}], "ent": [concise]}),
            json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Building:b"}], "entityList": [concise]}),
        ),
    ] {
        let aliasing = expansion(&engine, &json!({"ent": term})).await;
        let body = |attribute: &Value| {
            json!({
                "id": "urn:ngsi-ld:Thing:r",
                "type": "Thing",
                "r": attribute,
                "s": {"type": "Relationship", "object": "urn:ngsi-ld:Building:c", "entity": other}
            })
        };
        let received = aliasing.received(entity(&aliasing, &body(&held))).await.expect("the answer reads");
        let expected = core.received(entity(&core, &body(&as_core))).await.expect("the answer reads");
        pretty_assertions::assert_eq!(expected.linked.len(), 2);
        pretty_assertions::assert_eq!(received, expected, "{term}");
    }
}

/// JSON-LD 1.1 section 4.1.8: a property-scoped context applies to the value
/// of its term, so the attributes of a Linked Entity nested under such a term
/// are named as that context expands them, a concise one included.
#[tokio::test]
async fn a_linked_entity_under_a_term_with_a_scoped_context_is_read_under_that_context() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let aliasing = expansion(
        &engine,
        &json!({"ent": {"@id": ngsi("entity"), "@context": {"name": "https://example.org/name"}}}),
    )
    .await;
    let body = json!({
        "id": "urn:ngsi-ld:Thing:r",
        "type": "Thing",
        "r": {"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "ent": {"id": "urn:ngsi-ld:Building:b", "type": "Building", "name": "B"}}
    });
    let received = aliasing.received(entity(&aliasing, &body)).await.expect("the answer reads");
    let [linked] = received.linked.as_slice() else {
        panic!("one Linked Entity: {received:?}");
    };
    let names: Vec<&str> = linked.state.attributes().names().map(AttributeName::as_str).collect();
    pretty_assertions::assert_eq!(names, ["https://example.org/name"]);
}

/// Clause 4.5.23 nests a Linked Entity under a Relationship or a
/// `ListRelationship` alone: under a Property the member is refused, as the
/// core term's `entity` is refused there.
#[tokio::test]
async fn a_linked_entity_under_a_redefining_term_on_a_property_is_refused() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let aliasing = expansion(&engine, &json!({"ent": redefining(&json!({"@id": ngsi("entity")}))})).await;
    let body = json!({
        "id": "urn:ngsi-ld:Thing:r",
        "type": "Thing",
        "p": {"type": "Property", "value": 1, "ent": {"id": "urn:ngsi-ld:Building:b", "type": "Building"}}
    });
    let refusal = aliasing
        .received(entity(&aliasing, &body))
        .await
        .expect_err("a Property nests no Linked Entity");
    assert!(
        matches!(
            refusal,
            ReceivedRefusal::Expansion(ExpansionError::Refused(EntityRefusal::OutputOnlyMember { .. }))
        ),
        "{refusal:?}"
    );
}

/// A term typed `@json` makes the member a JSON literal, which is no entity.
#[tokio::test]
async fn a_linked_entity_member_that_expands_to_no_entity_is_refused() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let aliasing = expansion(&engine, &json!({"ent": {"@id": ngsi("entity"), "@type": "@json"}})).await;
    let body = json!({
        "id": "urn:ngsi-ld:Thing:r",
        "type": "Thing",
        "r": {"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "ent": {"id": "urn:ngsi-ld:Building:b", "type": "Building"}}
    });
    let refusal = aliasing.received(entity(&aliasing, &body)).await.expect_err("a JSON literal is no entity");
    assert!(
        matches!(refusal, ReceivedRefusal::NoLinkedEntityNode { member: RefusedMember::Entity }),
        "{refusal:?}"
    );
}

/// A term whose node objects read as no entity under the core term's reading
/// refuses the Linked Entity as the core term refuses it: an identifier map
/// makes node objects of its keys, which the compact model reads as an entity
/// without an `id`.
#[tokio::test]
async fn a_linked_entity_whose_node_objects_read_as_no_entity_is_refused() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let aliasing = expansion(&engine, &json!({"ent": {"@id": ngsi("entity"), "@container": "@id"}})).await;
    let body = json!({
        "id": "urn:ngsi-ld:Thing:r",
        "type": "Thing",
        "r": {"type": "Relationship", "object": "urn:ngsi-ld:Building:b", "ent": {"urn:ngsi-ld:Building:b": {"type": "Building"}}}
    });
    let refusal = aliasing.received(entity(&aliasing, &body)).await.expect_err("an identifier map is no entity");
    assert!(matches!(refusal, ReceivedRefusal::LinkedEntityUnread(_)), "{refusal:?}");
}
