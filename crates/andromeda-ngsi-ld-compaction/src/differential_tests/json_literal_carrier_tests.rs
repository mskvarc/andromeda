//! JSON literals read under a context defining a user term for `hasJSON` or
//! `hasValue` typed `@json`, from the walk and through the processor.
//!
//! Clause 5.5.7 gives the Core @context absolute precedence in compaction, so
//! a member whose IRI is a core term's is written under the core term, with
//! the core term's definition, whatever other term the read's context defines
//! for that IRI: a `JsonProperty`'s `json` as written, a Property's `value` as
//! the `@json` value object compaction makes of a JSON literal under the
//! untyped `value`.

use crate::{
    differential_tests::{
        corpus::{stamped, written},
        json_literal_corpus::{array_literals, body_context, other_literals},
        offline_engine,
        state_of,
    },
    processor_fallback::entity_through_processor,
    state_reading::walk_entity,
    term_context::TermContext,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{options::IdentifierCompaction, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{Value, json};

/// The NGSI-LD `hasJSON` IRI.
const HAS_JSON: &str = "https://uri.etsi.org/ngsi-ld/hasJSON";

/// The NGSI-LD `hasValue` IRI.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// The term `alias` for `carrier`, typed `@json`, with `container` when one
/// is given.
fn carrier_alias(alias: &str, carrier: &str, container: Option<&str>) -> Value {
    let mut definition = json!({"@id": carrier, "@type": "@json"});
    if let Some(container) = container {
        definition["@container"] = json!(container);
    }
    json!({alias: definition})
}

/// The entity `entity`, written under the core context, as the walk and as
/// the processor route compact it under `read_under`, each rendered.
async fn both_routes(engine: &JsonLdEngine, entity: Value, read_under: &ContextSpec) -> [Value; 2] {
    let stored = stamped(engine, vec![written("json-literal-carrier", entity, ContextSpec::none())]).await;
    let state = state_of(&stored[0].expanded);
    let compactor = engine.compactor(read_under);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let walked = walk_entity(&terms, &state, None, SysAttrsInclusion::Strip).expect("the walk decides the entity");
    let processed = entity_through_processor(&compactor, &terms, &state, None, SysAttrsInclusion::Strip)
        .await
        .expect("the processor compacts the entity");
    [walked, processed].map(|entity| {
        sonic_rs::to_string(&entity)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the compact entity renders")
    })
}

/// An entity holding the `JsonProperty` `tickets` whose `json` is `literal`.
fn holding_tickets(literal: &Value) -> Value {
    json!({"id": "urn:ngsi-ld:Thing:carrier", "type": "Thing", "tickets": {"type": "JsonProperty", "json": literal}})
}

/// An entity holding the Property `p` whose value is `literal`, written as a
/// `@json` value object.
fn holding_value(literal: &Value) -> Value {
    json!({"id": "urn:ngsi-ld:Thing:carrier", "type": "Thing", "p": {"type": "Property", "value": {"@value": literal, "@type": "@json"}}})
}

#[tokio::test]
async fn a_json_property_array_reads_back_as_written_under_a_term_for_has_json_typed_json_on_both_routes() {
    let engine = offline_engine();
    for container in [Some("@set"), None] {
        let context = body_context(&carrier_alias("payload", HAS_JSON, container));
        for literal in array_literals() {
            let [walked, processed] = both_routes(&engine, holding_tickets(&literal), &context).await;
            let expected = json!({"type": "JsonProperty", "json": literal});
            pretty_assertions::assert_eq!(walked["tickets"], expected, "walk, {container:?}, {literal}");
            pretty_assertions::assert_eq!(processed["tickets"], expected, "processor, {container:?}, {literal}");
        }
    }
}

#[tokio::test]
async fn a_json_value_object_array_reads_back_under_the_core_value_beside_a_term_for_has_value_typed_json_on_both_routes() {
    let engine = offline_engine();
    for container in [Some("@set"), None] {
        let context = body_context(&carrier_alias("v", HAS_VALUE, container));
        for literal in array_literals() {
            let [walked, processed] = both_routes(&engine, holding_value(&literal), &context).await;
            let expected = json!({"@value": literal, "type": "@json"});
            pretty_assertions::assert_eq!(walked["p"]["value"], expected, "walk, {container:?}");
            pretty_assertions::assert_eq!(processed["p"]["value"], expected, "processor, {container:?}");
        }
    }
}

#[tokio::test]
async fn a_literal_that_is_no_array_reads_back_under_the_core_carrier_beside_a_term_for_it_typed_json_without_a_container() {
    let engine = offline_engine();
    let tickets = body_context(&carrier_alias("payload", HAS_JSON, None));
    let value = body_context(&carrier_alias("v", HAS_VALUE, None));
    for literal in other_literals() {
        let [walked, processed] = both_routes(&engine, holding_tickets(&literal), &tickets).await;
        let expected = json!({"type": "JsonProperty", "json": literal});
        pretty_assertions::assert_eq!(walked["tickets"], expected, "walk, {literal}");
        pretty_assertions::assert_eq!(processed["tickets"], expected, "processor, {literal}");
        let [walked, processed] = both_routes(&engine, holding_value(&literal), &value).await;
        let expected = json!({"@value": literal, "type": "@json"});
        pretty_assertions::assert_eq!(walked["p"]["value"], expected, "walk, {literal}");
        pretty_assertions::assert_eq!(processed["p"]["value"], expected, "processor, {literal}");
    }
}
