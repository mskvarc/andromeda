//! An entity a peer sent, holding an output member under a term that
//! redefines its core term, reads as the same entity holding the member under
//! the core term: the member is taken out of the processor's expansion of the
//! entity rather than out of the compact entity.

use crate::{entity_expansion::EntityExpansion, error::ExpansionError, received_state::ReceivedRefusal};
use andromeda_json_literal::{JsonLiteral, piece::JsonPiece};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_entity::refusal::EntityRefusal;
use andromeda_ngsi_ld_model::entity::Entity;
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

/// Clause 4.5.23: a Linked Entity a peer nests under `entity` or `entityList`
/// written under a term that redefines it is read beside the entity as the
/// entity node it expands to, as one nested under the core term is.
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
        matches!(refusal, ReceivedRefusal::Expansion(ExpansionError::Refused(EntityRefusal::Malformed { .. }))),
        "{refusal:?}"
    );
}
