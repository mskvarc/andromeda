//! JSON literals read back as written, from the walk and through the
//! processor.
//!
//! Clause 4.5.24.2 makes the `json` of a `JsonProperty` data "never subject to
//! JSON-LD term expansion or compaction", clause 5.5.7 holds `JsonProperty`
//! values "by definition not available for expansion and compaction", and
//! clause 4.6.4 returns "the original content", so a JSON literal reads back as
//! written whichever route compacts the entity holding it.

use crate::{
    differential_tests::{
        contexts::{index_container_terms, nest_terms},
        corpus::{stamped, written},
        json_literal_corpus::{
            SETTINGS,
            array_literals,
            body_context,
            generated_cases,
            json_literal_arrays,
            json_literal_terms,
            other_literals,
            settings_term,
        },
        now,
        offline_engine,
        oracle,
        rendered,
        state_of,
    },
    entity_compactor::{EntityCompactor, EntityRead},
    state_reading::{WalkError, walk_entity},
    term_context::TermContext,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{options::IdentifierCompaction, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::attribute::instance::{Attribute, AttributeValue};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{Value, json};

/// The compact entity the walk reads `entity` back as, written under
/// `written_under` and read under `read_under`.
async fn walked(engine: &JsonLdEngine, entity: Value, written_under: ContextSpec, read_under: &ContextSpec) -> Value {
    let stored = stamped(engine, vec![written("json-literal", entity, written_under)]).await;
    let state = state_of(&stored[0].expanded);
    let compactor = engine.compactor(read_under);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let walked = walk_entity(&terms, &state, None, SysAttrsInclusion::Strip).expect("the walk decides the entity");
    sonic_rs::to_string(&walked)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the compact entity renders")
}

/// An entity holding one Property `p` whose value is `value`.
fn holding(value: &Value) -> Value {
    json!({"id": "urn:ngsi-ld:Thing:json-literal", "type": "Thing", "p": {"type": "Property", "value": value}})
}

#[tokio::test]
async fn a_member_under_a_json_term_without_a_container_reads_back_as_written_from_the_walk() {
    let engine = offline_engine();
    let context = body_context(&settings_term());
    for literal in array_literals().into_iter().chain(other_literals()).chain([Value::new()]) {
        let value = json!({"settings": literal});
        let read = walked(&engine, holding(&value), context.clone(), &context).await;
        pretty_assertions::assert_eq!(read["p"]["value"], value, "{literal}");
    }
}

#[tokio::test]
async fn a_json_property_reads_back_as_written_from_the_walk_under_the_core_context() {
    let engine = offline_engine();
    let core = ContextSpec::core_only();
    let literals = array_literals()
        .into_iter()
        .chain(other_literals())
        .chain([json!([{"id": "a"}]), json!([{"a": 1}, [1, 2], "text"])]);
    for literal in literals {
        let entity = json!({"id": "urn:ngsi-ld:Thing:tickets", "type": "Thing", "tickets": {"type": "JsonProperty", "json": literal}});
        let read = walked(&engine, entity, ContextSpec::none(), &core).await;
        pretty_assertions::assert_eq!(read["tickets"], json!({"type": "JsonProperty", "json": literal}), "{literal}");
    }
}

/// Clause 5.5.7: the Core @context takes absolute precedence in compaction,
/// so the user term for `hasValue` typed `@json` is never selected and the
/// literal is written under the untyped core `value` as a `@json` value
/// object.
#[tokio::test]
async fn a_value_written_as_a_json_value_object_reads_back_under_the_core_value_from_the_walk_beside_a_json_term_for_has_value() {
    let engine = offline_engine();
    let context = body_context(&json_literal_terms());
    for literal in array_literals().into_iter().chain(other_literals()) {
        let entity = holding(&json!({"@value": literal, "@type": "@json"}));
        let read = walked(&engine, entity, ContextSpec::none(), &context).await;
        pretty_assertions::assert_eq!(read["p"]["value"], json!({"@value": literal, "type": "@json"}), "{literal}");
    }
}

/// JSON-LD 1.1 API section 6.1 adds the items of a term whose container is
/// `@set` as an array; the JSON of an array literal is that array.
#[tokio::test]
async fn an_array_literal_under_a_json_term_with_a_set_container_reads_back_as_written_from_the_walk() {
    let engine = offline_engine();
    let written_under = body_context(&settings_term());
    let read_under = body_context(&json!({"settings": {"@id": SETTINGS, "@type": "@json", "@container": "@set"}}));
    for literal in array_literals() {
        let value = json!({"settings": literal});
        let read = walked(&engine, holding(&value), written_under.clone(), &read_under).await;
        pretty_assertions::assert_eq!(read["p"]["value"], value, "{literal}");
    }
}

/// Under a term with `@nest` or an `@index` container for an unrelated
/// Attribute, the processor compacts the whole Entity, and every JSON literal
/// array in it reads back as the core term writes it: a `JsonProperty`'s
/// `json` as written, a Property's `value` as a `@json` value object.
#[tokio::test]
async fn every_json_literal_array_reads_back_as_written_through_the_processor() {
    let engine = offline_engine();
    let mut entity = json_literal_arrays();
    entity["speed"] = json!({"type": "Property", "value": 1});
    entity["location"] = json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}});
    let stored = stamped(&engine, vec![written("json-literal-arrays", entity, body_context(&settings_term()))]).await;
    let state = state_of(&stored[0].expanded);
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    for (name, terms) in [("nest", nest_terms()), ("index-container", index_container_terms())] {
        let spec = body_context(&json!([terms, json_literal_terms()]));
        let compactor = engine.compactor(&spec);
        let context = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
        assert!(
            matches!(walk_entity(&context, &state, None, SysAttrsInclusion::Strip), Err(WalkError::Undecidable(_))),
            "{name} leaves the entity to the processor"
        );
        let compacted = EntityCompactor::new(&compactor).entity(&state, &read).await.expect("the entity compacts");
        let compacted = sonic_rs::to_string(&compacted)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the compact entity renders");
        for (attribute, literal) in [
            ("ticketsEmpty", json!([])),
            ("ticketsOne", json!([{"code": "a"}])),
            ("ticketsTwo", json!([{"a": 1}, {"b": 2}])),
            ("ticketsNested", json!([[1, 2]])),
        ] {
            pretty_assertions::assert_eq!(compacted[attribute]["json"], literal, "{attribute} under {name}");
        }
        for (attribute, literal) in [
            ("settingsEmpty", json!([])),
            ("settingsOne", json!([1])),
            ("settingsNested", json!([[1, 2]])),
            ("settingsTwo", json!([1, 2])),
        ] {
            pretty_assertions::assert_eq!(compacted[attribute]["value"], json!({"settings": literal}), "{attribute} under {name}");
        }
        for (attribute, literal) in [
            ("literalEmpty", json!([])),
            ("literalOne", json!([{"code": "a"}])),
            ("literalNested", json!([[1, 2]])),
            ("literalTwo", json!([1, 2])),
        ] {
            pretty_assertions::assert_eq!(
                compacted[attribute]["value"],
                json!({"@value": literal, "type": "@json"}),
                "{attribute} under {name}"
            );
        }
    }
}

/// Each generated entity reads back alike from the walk and through the
/// processor under the context it was read under, with and without its
/// system times.
#[tokio::test]
async fn every_generated_json_literal_case_reads_back_alike_on_both_routes() {
    let engine = offline_engine();
    for case in generated_cases() {
        let stored = stamped(&engine, vec![written(case.name, case.entity, case.written_under)]).await;
        let stored = &stored[0].expanded;
        let compactor = engine.compactor(&case.read_under);
        let typed = EntityCompactor::new(&compactor);
        for sys_attrs in [SysAttrsInclusion::Include, SysAttrsInclusion::Strip] {
            let read = EntityRead {
                id_override: None,
                sys_attrs,
                now: now(),
            };
            let expected = rendered(oracle::processor_entity(&compactor, stored, None, sys_attrs, now()).await);
            let actual = rendered(typed.entity(&state_of(stored), &read).await.map_err(|error| error.to_string()));
            assert!(actual.is_ok(), "{} with {sys_attrs:?}: {actual:?}", case.name);
            pretty_assertions::assert_eq!(actual, expected, "{} with {sys_attrs:?}", case.name);
        }
    }
}

/// A `@json` term that carries an `@index` container or a `@nest` of its own
/// leaves the Entity to the processor. The index map writes the literal under
/// `@none` (JSON-LD 1.1 API, Compaction Algorithm step 12.8.9.9) and the nest
/// writes the member inside the nest object (step 12.8.2); the literal inside
/// either is the one written.
#[tokio::test]
async fn a_json_term_with_its_own_index_container_or_nest_writes_the_literal_as_written_through_the_processor() {
    let engine = offline_engine();
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let indexed = body_context(&json!({"settings": {"@id": SETTINGS, "@type": "@json", "@container": "@index"}}));
    let nested = body_context(&json!({"n": "@nest", "settings": {"@id": SETTINGS, "@type": "@json", "@nest": "n"}}));
    for literal in array_literals().into_iter().chain(other_literals()) {
        let stored = stamped(
            &engine,
            vec![written("json-literal", holding(&json!({"settings": literal})), body_context(&settings_term()))],
        )
        .await;
        let state = state_of(&stored[0].expanded);
        for (name, context, expected) in [
            ("index", &indexed, json!({"settings": {"@none": literal}})),
            ("nest", &nested, json!({"n": {"settings": literal}})),
        ] {
            let compactor = engine.compactor(context);
            let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
            assert!(
                matches!(walk_entity(&terms, &state, None, SysAttrsInclusion::Strip), Err(WalkError::Undecidable(_))),
                "{name} leaves the entity to the processor"
            );
            let compacted = EntityCompactor::new(&compactor).entity(&state, &read).await.expect("the entity compacts");
            let compacted = sonic_rs::to_string(&compacted)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the compact entity renders");
            pretty_assertions::assert_eq!(compacted["p"]["value"], expected, "{name}, {literal}");
        }
    }
}

/// The stored document of an Entity whose `JsonProperty` `tickets` holds the
/// literal `literal`, written as the store writes it.
fn stored_json_property(literal: &str) -> String {
    format!(
        r#"[{{"@id":"urn:ngsi-ld:Thing:1","@type":["https://example.org/Thing"],"https://example.org/tickets":[{{"@type":["https://uri.etsi.org/ngsi-ld/JsonProperty"],"https://uri.etsi.org/ngsi-ld/hasJSON":[{{"@type":"@json","@value":{literal}}}]}}]}}]"#
    )
}

/// The text of the literal the `JsonProperty` `tickets` of the stored
/// document `stored` reads back as under `context`.
async fn read_back_literal(engine: &JsonLdEngine, stored: &str, context: &ContextSpec) -> String {
    let state = EntityState::from_slice(stored.as_bytes()).expect("the stored document decodes");
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let compactor = engine.compactor(context);
    let entity = EntityCompactor::new(&compactor).entity(&state, &read).await.expect("the entity compacts");
    let name: AttributeName = "https://example.org/tickets".parse().expect("an attribute name");
    let Some(AttributeValue::Single(attribute)) = entity.attrs.get(&name) else {
        panic!("tickets is one instance: {:?}", entity.attrs);
    };
    let Attribute::JsonProperty(property) = attribute.as_ref() else {
        panic!("tickets is a JsonProperty: {attribute:?}");
    };
    property.json.read().map(|literal| literal.text().to_owned()).expect("the literal is read")
}

/// JSON-LD 1.1 API, Value Compaction: a `@json` value under a term typed
/// `@json` compacts to its JSON, so the literal reads back as the JSON value
/// it holds, its members in the order of their names and each string quoted
/// as the JSON writer quotes it, under the Core @context and under a context
/// giving `hasJSON` a term of its own.
#[tokio::test]
async fn a_json_property_reads_back_with_its_members_in_name_order_and_its_strings_quoted_again() {
    let engine = offline_engine();
    let stored = stored_json_property(r#"{"b":[1.5,"x\u00e9\"y\/z",{"z":1,"y":2}],"a":{"d":null,"c":true},"\u00e9":"\ud83d\ude00"}"#);
    let own_term = body_context(&json!({"payload": {"@id": "https://uri.etsi.org/ngsi-ld/hasJSON", "@type": "@json"}}));
    for context in [ContextSpec::core_only(), own_term] {
        pretty_assertions::assert_eq!(
            read_back_literal(&engine, &stored, &context).await,
            r#"{"a":{"c":true,"d":null},"b":[1.5,"xé\"y/z",{"y":2,"z":1}],"é":"😀"}"#
        );
    }
}
