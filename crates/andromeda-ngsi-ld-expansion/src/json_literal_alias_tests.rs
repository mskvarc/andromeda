//! A JSON literal written under a user term typed `@json` is read whole, as
//! JSON-LD 1.1 expansion reads the value of a term with that type mapping
//! (JSON-LD 1.1 API, Expansion Algorithm step 13.6), whatever the term's
//! container. A term for `hasJSON` expands a value as `json` does, so the
//! typed walk writes the literal the processor writes; a term for `hasValue`
//! redefines `value`, so the member is held as written and the processor
//! expands it under the term.

use crate::{
    entity_expansion::EntityExpansion,
    normalization::Normalization,
    processor_decoding::decode_entity,
    typed_expander::TypedExpander,
    typed_expansion::TypedExpansion,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_model::{
    attribute::{
        instance::{Attribute, AttributeValue},
        value_member::ValueMember,
    },
    entity::Entity,
    request_body::RequestBody,
};
use sonic_rs::{Value, json};

/// The JSON literals each case writes.
fn literals() -> [Value; 8] {
    [
        json!([]),
        json!([1]),
        json!([[1, 2]]),
        json!([1, 2]),
        json!([{"code": "a"}]),
        json!({"code": "a"}),
        json!("s"),
        json!(5),
    ]
}

/// The term `alias` for `iri`, typed `@json`, with `container` when given.
fn json_term(alias: &str, iri: &str, container: Option<&str>) -> ContextSpec {
    let mut definition = json!({"@id": iri, "@type": "@json"});
    if let Some(container) = container {
        definition["@container"] = json!(container);
    }
    ContextSpec::from_body(JsonLiteral::admit(&json!({alias: definition}).to_string()).expect("an admissible context"))
}

/// A Property value written under a term for `hasValue` typed `@json`, with or
/// without `@set`, is the JSON literal of the value as written
/// (JSON-LD 1.1 API, Expansion Algorithm step 13.6, and clause 5.5.7): the
/// member is held as written, never unwrapped, and stored as the processor
/// reads the body, which is the core `value` holding the `@json` value object.
#[tokio::test]
async fn a_value_under_a_term_for_has_value_typed_json_is_stored_as_the_json_literal_written() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let core = EntityExpansion::prepare(&engine, &ContextSpec::none())
        .await
        .expect("the core context processes");
    for container in [Some("@set"), None] {
        let expansion = EntityExpansion::prepare(&engine, &json_term("v", "https://uri.etsi.org/ngsi-ld/hasValue", container))
            .await
            .expect("the context processes");
        for literal in literals() {
            let body = json!({"id": "urn:ngsi-ld:Thing:v", "type": "Thing", "reading": {"type": "Property", "v": literal}}).to_string();
            let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), expansion.context().terms().reading()).expect("the body reads");
            let Some(AttributeValue::Single(instance)) = entity.attrs.values().next() else {
                panic!("one instance");
            };
            let Attribute::Property(property) = instance.as_ref() else {
                panic!("a Property");
            };
            assert!(matches!(property.value, ValueMember::Redefined), "{container:?}, {literal}");
            let held: Vec<(&str, Value)> = property
                .common
                .redefined
                .iter()
                .map(|member| (member.key().as_str(), sonic_rs::from_str(member.value().piece().text()).expect("JSON")))
                .collect();
            pretty_assertions::assert_eq!(held, vec![("v", literal.clone())], "{container:?}");
            let stored = expansion.entity(&entity, Normalization::Entity).await.expect("the entity expands");
            let processor = decode_entity(
                expansion
                    .context()
                    .expand_text(&engine, body.as_bytes())
                    .await
                    .expect("the processor expands the body"),
            )
            .expect("the expansion decodes");
            pretty_assertions::assert_eq!(stored, processor, "{container:?}, {literal}");
            let core_body =
                json!({"id": "urn:ngsi-ld:Thing:v", "type": "Thing", "reading": {"type": "Property", "value": {"@value": literal, "@type": "@json"}}})
                    .to_string();
            let as_core = decode_entity(
                core.context()
                    .expand_text(&engine, core_body.as_bytes())
                    .await
                    .expect("the processor expands the body"),
            )
            .expect("the expansion decodes");
            pretty_assertions::assert_eq!(stored, as_core, "{container:?}, {literal}");
        }
    }
}

/// An array of one element written under a term for `hasJSON` typed `@json`
/// with `@set` is the literal array, never its element: step 13.6
/// takes the value of a term typed `@json` whole before any container
/// applies, whether or not the term redefines `json`.
#[tokio::test]
async fn an_array_of_one_under_a_set_term_for_has_json_typed_json_is_stored_as_the_array() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let expansion = EntityExpansion::prepare(&engine, &json_term("payload", "https://uri.etsi.org/ngsi-ld/hasJSON", Some("@set")))
        .await
        .expect("the context processes");
    for literal in [json!(["x"]), json!([{"code": "a"}]), json!([[1]])] {
        let body = json!({"id": "urn:ngsi-ld:Thing:payload", "type": "Thing", "tickets": {"type": "JsonProperty", "payload": literal}}).to_string();
        let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), expansion.context().terms().reading()).expect("the body reads");
        let read = sonic_rs::to_string(&entity)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the entity renders");
        pretty_assertions::assert_eq!(&read["tickets"]["json"], &literal);
        let stored = expansion.entity(&entity, Normalization::Entity).await.expect("the entity expands");
        let processor = decode_entity(
            expansion
                .context()
                .expand_text(&engine, body.as_bytes())
                .await
                .expect("the processor expands the body"),
        )
        .expect("the expansion decodes");
        pretty_assertions::assert_eq!(stored, processor, "{literal}");
    }
}

#[tokio::test]
async fn a_json_literal_under_a_term_for_has_json_typed_json_is_read_whole_and_expands_as_the_processor_expands_it() {
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let literals = literals();
    for container in [Some("@set"), None] {
        let context = engine
            .expansion_context(&json_term("payload", "https://uri.etsi.org/ngsi-ld/hasJSON", container))
            .await
            .expect("the context processes");
        for literal in &literals {
            let body = json!({"id": "urn:ngsi-ld:Thing:payload", "type": "Thing", "tickets": {"type": "JsonProperty", "payload": literal}}).to_string();
            let entity = Entity::<AttributeValue>::from_request_text(body.as_bytes(), context.terms().reading()).expect("the body reads");
            let read = sonic_rs::to_string(&entity)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the entity renders");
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
