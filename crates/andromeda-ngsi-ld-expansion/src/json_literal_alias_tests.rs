//! A JSON literal written under a user term for `hasJSON` typed `@json` is
//! read whole, as JSON-LD 1.1 expansion reads the value of a term with that
//! type mapping (JSON-LD 1.1 API, Expansion Algorithm step 13.6), whatever
//! the term's container, so the typed walk writes the literal the processor
//! writes.

use crate::{normalization::Normalization, processor_decoding::decode_entity, typed_expander::TypedExpander, typed_expansion::TypedExpansion};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_model::{attribute::instance::AttributeValue, entity::Entity, request_body::RequestBody};
use serde_json::json;

#[tokio::test]
async fn a_json_literal_under_a_term_for_has_json_typed_json_is_read_whole_and_expands_as_the_processor_expands_it() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let literals = [
        json!([]),
        json!([1]),
        json!([[1, 2]]),
        json!([1, 2]),
        json!([{"code": "a"}]),
        json!({"code": "a"}),
        json!("s"),
        json!(5),
    ];
    for container in [Some("@set"), None] {
        let mut definition = json!({"@id": "https://uri.etsi.org/ngsi-ld/hasJSON", "@type": "@json"});
        if let Some(container) = container {
            definition["@container"] = json!(container);
        }
        let spec = ContextSpec::from_body(JsonLiteral::admit(&json!({"payload": definition}).to_string()).expect("an admissible context"));
        let context = engine.expansion_context(&spec).await.expect("the context processes");
        for literal in &literals {
            let body = json!({"id": "urn:ngsi-ld:Thing:payload", "type": "Thing", "tickets": {"type": "JsonProperty", "payload": literal}}).to_string();
            let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), context.terms().reading()).expect("the body reads");
            let read = serde_json::to_value(&entity).expect("the entity renders");
            pretty_assertions::assert_eq!(&read["tickets"]["json"], literal, "{container:?}");
            let TypedExpansion::Expanded(typed) = TypedExpander::new(&context).entity(&entity, Normalization::Entity).expect("the entity expands") else {
                panic!("the walk expands the entity itself");
            };
            let processor =
                decode_entity(context.expand_text(&engine, body.as_bytes()).await.expect("the processor expands the body")).expect("the expansion decodes");
            pretty_assertions::assert_eq!(typed, processor, "{container:?}, {literal}");
        }
    }
}
