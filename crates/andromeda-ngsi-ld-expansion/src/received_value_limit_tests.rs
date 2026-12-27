//! What a peer sent is held to the entity value limit, whichever expansion
//! reads it: the typed walk, or the JSON-LD processor for a document the walk
//! declines.

use crate::{
    declined_value_tests::{assert_refused, limit, numbers},
    entity_expansion::EntityExpansion,
    error::ExpansionError,
    received_state::ReceivedRefusal,
};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_model::{entity::Entity, temporal::temporal_entity::TemporalEntity};
use sonic_rs::{Value, json};
use std::fmt::Debug;

/// The contexts every scenario runs under: one the typed walk reads, and one
/// whose scoped context keeps it from propagating, which the walk declines.
fn contexts() -> [Value; 2] {
    let speed = "https://example.org/speed";
    [json!({"speed": speed}), json!({"speed": {"@id": speed, "@context": {"@propagate": false}}})]
}

fn engine() -> JsonLdEngine {
    JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds")
}

/// An expansion under `context` of documents a peer sent, held to `values`.
async fn received<'e>(engine: &'e JsonLdEngine, context: &Value, values: usize) -> EntityExpansion<'e> {
    let spec = ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"));
    let expansion = EntityExpansion::prepare(engine, &spec).await.expect("the context processes");
    expansion.bounded_as_received(limit(values))
}

/// `body` read as an entity a peer sent is read.
fn entity(expansion: &EntityExpansion<'_>, body: &Value) -> Entity {
    let text = RawJson::validated(body.to_string()).expect("the body is JSON");
    Entity::from_node(expansion.context().reading().read(text.piece())).expect("the body reads")
}

/// `body` read as a Temporal Evolution a peer answered with is read.
fn evolution(expansion: &EntityExpansion<'_>, body: &Value) -> TemporalEntity {
    let text = RawJson::validated(body.to_string()).expect("the body is JSON");
    TemporalEntity::from_node(expansion.context().reading().read(text.piece())).expect("the body reads")
}

/// Assert that the expansion of a received entity was refused for passing
/// `values` values.
fn assert_received_refused<T: Debug>(outcome: Result<T, ReceivedRefusal>, values: usize) {
    match outcome {
        Err(ReceivedRefusal::Expansion(error)) => assert_refused::<()>(Err(error), values),
        other => panic!("expected the value limit of {values} to refuse the entity, got {other:?}"),
    }
}

/// A thing whose `speed` is `attribute`.
fn thing(attribute: &Value) -> Value {
    json!({"id": "urn:ngsi-ld:Thing:1", "type": "Thing", "speed": attribute})
}

/// A Property value of as many numbers as the limit is read, and one more is
/// refused, in an answer and in a notification alike.
#[tokio::test]
async fn an_entity_a_peer_sent_is_held_to_the_value_limit() {
    let engine = engine();
    for context in contexts() {
        let expansion = received(&engine, &context, 5).await;
        let read = |count| entity(&expansion, &thing(&json!({"type": "Property", "value": numbers(count)})));
        assert!(expansion.received(read(5)).await.is_ok(), "{context}");
        assert_received_refused(expansion.received(read(6)).await, 5);
        assert!(expansion.notified(read(5)).await.is_ok(), "{context}");
        assert_received_refused(expansion.notified(read(6)).await, 5);
    }
}

/// Clause 4.5.23: an answer nests Linked Entities, which no write may, so a
/// bounded answer still reads them, each held to the limit.
#[tokio::test]
async fn a_linked_entity_nested_in_an_answer_is_read_and_held_to_the_value_limit() {
    let engine = engine();
    let term = json!({"@id": "https://uri.etsi.org/ngsi-ld/entity", "@type": "@id"});
    for (context, member) in [
        (contexts()[0].clone(), "entity"),
        (contexts()[1].clone(), "entity"),
        (json!({"speed": "https://example.org/speed", "ent": term}), "ent"),
    ] {
        let expansion = received(&engine, &context, 8).await;
        let nesting = |count| {
            let linked = json!({"id": "urn:ngsi-ld:Thing:2", "type": "Thing", "size": {"type": "Property", "value": numbers(count)}});
            entity(
                &expansion,
                &thing(&json!({"type": "Relationship", "object": "urn:ngsi-ld:Thing:2", member: linked})),
            )
        };
        let answered = expansion.received(nesting(2)).await.expect("the answer reads");
        pretty_assertions::assert_eq!(answered.linked.len(), 1, "{context}");
        assert_received_refused(expansion.received(nesting(9)).await, 8);
    }
}

/// Table 5.2.14-1 `showChanges`: the value before the change is expanded beside
/// the present one, so it is held to the limit too, also where a member held as
/// written hands the notification to the processor.
#[tokio::test]
async fn a_previous_value_a_peer_notified_is_held_to_the_value_limit() {
    let engine = engine();
    let held = json!({"@id": "https://uri.etsi.org/ngsi-ld/unitCode", "@container": "@set"});
    for (context, unit) in [
        (contexts()[0].clone(), "unitCode"),
        (contexts()[1].clone(), "unitCode"),
        (json!({"speed": "https://example.org/speed", "unit": held}), "unit"),
    ] {
        let expansion = received(&engine, &context, 6).await;
        let changed = |count| {
            entity(
                &expansion,
                &thing(&json!({"type": "Property", "value": 1, unit: "KMH", "previousValue": numbers(count)})),
            )
        };
        let notified = expansion.notified(changed(4)).await.expect("the notification reads");
        assert!(notified.previous.is_some(), "{context}");
        assert_received_refused(expansion.notified(changed(7)).await, 6);
    }
}

/// A Temporal Evolution grows with every instance recorded, so its instances
/// together may pass the limit, and one of them alone may not.
#[tokio::test]
async fn each_instance_of_a_history_a_peer_answered_is_held_to_the_value_limit() {
    let engine = engine();
    for context in contexts() {
        let expansion = received(&engine, &context, 4).await;
        let history = |counts: &[u32]| {
            let instances: Vec<Value> = counts
                .iter()
                .map(|count| {
                    json!({
                        "type": "Property",
                        "value": numbers(*count),
                        "observedAt": "2024-01-01T00:00:00Z",
                        "accuracy": {"type": "Property", "value": 1}
                    })
                })
                .collect();
            evolution(&expansion, &thing(&Value::from(instances)))
        };
        let document = expansion.temporal(history(&[3, 3, 3])).await.expect("the history reads");
        pretty_assertions::assert_eq!(document.instance_count(), 3, "{context}");
        // The value of the sub-attribute counts with the instance it is of.
        let refused: Result<_, ExpansionError> = expansion.temporal(history(&[1, 4, 1])).await;
        assert_refused(refused, 4);
    }
}
