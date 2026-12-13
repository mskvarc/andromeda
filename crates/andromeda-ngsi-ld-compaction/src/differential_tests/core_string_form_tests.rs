//! The NGSI-LD Strings the Core terms with no type mapping hold (`unitCode`,
//! `scope` and the Null of a deleted geometry) read back under a context with
//! a default `@language` or `@direction`, beside the geometry a clause 4.7.2
//! string encodes.
//!
//! The broker stores such a String untagged: a language or a direction is no
//! part of it (Table 5.2.5-1). JSON-LD 1.1 API section 6.3.2 compacts an
//! untagged string under a term with no type mapping to the bare string only
//! where neither a default language nor a default direction is in force, so
//! under one it writes `{"@value": ...}`. Every route of the read path reads
//! that answer, and the answer expands to the stored entity again. A geometry
//! written as a JSON string is held as the geometry it encodes, so it reads
//! back as that geometry object under any context, never as a value object.

use crate::{
    differential_tests::{
        corpus::{self, StoredDocument, written},
        json_literal_corpus::body_context,
        now,
        offline_engine,
        oracle::expanded,
        state_of,
    },
    entity_compactor::{EntityCompactor, EntityRead},
    processor_fallback::entity_through_processor,
    state_reading::walk_entity,
    term_context::TermContext,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{expanded_document_text::expanded_document_text, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_model::{
    entity::Entity,
    entity_system_times::EntitySystemTimes,
    temporal::{temporal_attribute::TemporalAttribute, temporal_document::TemporalDocument},
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use indexmap::IndexMap;
use sonic_rs::{Value, json};

/// The Point a clause 4.7.2 string encodes, as the broker stores it.
fn point() -> Value {
    json!({"type": "Point", "coordinates": [1, 2]})
}

/// The contexts that set a default language, a default direction, or both.
fn defaulting_contexts() -> Vec<(&'static str, ContextSpec)> {
    vec![
        ("language", body_context(&json!({"@language": "fr"}))),
        ("direction", body_context(&json!({"@direction": "rtl"}))),
        ("language-and-direction", body_context(&json!({"@language": "en", "@direction": "ltr"}))),
    ]
}

/// An entity holding every Core String a default language compacts to a
/// value object, written under the core context alone.
fn core_strings() -> Value {
    json!({
        "id": "urn:ngsi-ld:Thing:core-strings",
        "type": "Thing",
        "scope": ["/Madrid", "/Fleet"],
        "temperature": {"type": "Property", "value": 21, "unitCode": "CEL"},
        "area": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "unitCode": "MTR"},
        "readings": {"type": "ListProperty", "valueList": [1, 2], "unitCode": "CEL"},
        "footprint": {"type": "GeoProperty", "value": point()}
    })
}

/// The stored document `entity` written under `spec` is.
async fn stored(engine: &JsonLdEngine, name: &'static str, entity: Value, spec: ContextSpec) -> StoredDocument {
    corpus::stamped(engine, vec![written(name, entity, spec)])
        .await
        .pop()
        .expect("one stored document")
}

/// The answer each route of the read path gives for `stored` under `spec`,
/// rendered, beside the route's name.
async fn answers(engine: &JsonLdEngine, stored: &StoredDocument, spec: &ContextSpec) -> Vec<(&'static str, Result<Value, String>)> {
    let state = state_of(&stored.expanded);
    let compactor = engine.compactor(spec);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"));
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let rendered = |entity: Entity| {
        sonic_rs::to_string(&entity)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the answer renders")
    };
    vec![
        (
            "walk",
            walk_entity(&terms, &state, None, SysAttrsInclusion::Strip)
                .map(rendered)
                .map_err(|error| format!("{error:?}")),
        ),
        (
            "processor",
            entity_through_processor(&compactor, &terms, &state, None, SysAttrsInclusion::Strip)
                .await
                .map(rendered)
                .map_err(|error| error.to_string()),
        ),
        (
            "read",
            EntityCompactor::new(&compactor)
                .entity(&state, &read)
                .await
                .map(rendered)
                .map_err(|error| error.to_string()),
        ),
    ]
}

/// The Core Strings of an answer, the scope and the three unit codes, and
/// the geometry a string encodes.
fn strings_of(answer: &Value) -> Value {
    json!([
        answer["scope"],
        answer["temperature"]["unitCode"],
        answer["area"]["unitCode"],
        answer["readings"]["unitCode"],
        answer["footprint"]["value"]
    ])
}

/// The written document `answer` expands to under `spec`.
async fn expanded_again(engine: &JsonLdEngine, answer: &Value, spec: &ContextSpec) -> EntityDocument {
    let context = engine.expansion_context(spec).await.expect("the context processes");
    let text = sonic_rs::to_vec(answer).expect("the answer renders");
    let expanded = expanded_document_text(context.expand_text(engine, &text).await.expect("the answer expands"));
    EntityDocument::from_slice(expanded.as_bytes()).expect("the expanded document decodes")
}

/// The written document an expanded entity is.
fn document_of(expanded: &Value) -> EntityDocument {
    EntityDocument::from_slice(&sonic_rs::to_vec(expanded).expect("the document renders")).expect("the expanded document decodes")
}

/// Clause 6.3.2 limits what a read compacts, never which entity it can: under
/// a default language or direction every corpus document reads on the read
/// path, as the processor compacts it.
#[tokio::test]
async fn every_stored_document_reads_under_a_default_language_or_direction() {
    let engine = offline_engine();
    let corpus = corpus::stored_documents(&engine).await;
    for (name, spec) in defaulting_contexts() {
        for document in &corpus {
            for (route, answer) in answers(&engine, document, &spec).await {
                assert!(answer.is_ok(), "{} under {name} on the {route}: {answer:?}", document.name);
            }
        }
    }
}

/// JSON-LD 1.1 API section 6.3.2: under a default language or direction an
/// untagged String compacts to a value object, on every route alike, and the
/// geometry a string encodes to the geometry object.
#[tokio::test]
async fn core_strings_read_back_as_value_objects_under_a_default_language_or_direction() {
    let engine = offline_engine();
    let stored = stored(&engine, "core-strings", core_strings(), ContextSpec::none()).await;
    let expected = json!([
        [{"@value": "/Madrid"}, {"@value": "/Fleet"}],
        {"@value": "CEL"},
        {"@value": "MTR"},
        {"@value": "CEL"},
        point()
    ]);
    for (name, spec) in defaulting_contexts() {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            let answer = answer.unwrap_or_else(|error| panic!("{name} on the {route}: {error}"));
            pretty_assertions::assert_eq!(strings_of(&answer), expected, "{name} on the {route}");
        }
    }
}

/// Under the core context, which sets no default language, the same Strings
/// compact bare.
#[tokio::test]
async fn core_strings_read_back_bare_under_the_core_context() {
    let engine = offline_engine();
    let stored = stored(&engine, "core-strings", core_strings(), ContextSpec::none()).await;
    let expected = json!([["/Madrid", "/Fleet"], "CEL", "MTR", "CEL", point()]);
    for spec in [ContextSpec::none(), ContextSpec::core_only()] {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            pretty_assertions::assert_eq!(strings_of(&answer.expect("the entity reads")), expected, "{route}");
        }
    }
}

/// A value object holds the untagged String, so the answer read under a
/// default language expands under the same context to the stored entity.
#[tokio::test]
async fn an_answer_under_a_default_language_expands_to_the_stored_entity() {
    let engine = offline_engine();
    let stored = stored(&engine, "core-strings", core_strings(), ContextSpec::none()).await;
    let document = document_of(&expanded(&engine, &core_strings(), &ContextSpec::none()).await);
    for (name, spec) in defaulting_contexts() {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            let answer = answer.unwrap_or_else(|error| panic!("{name} on the {route}: {error}"));
            pretty_assertions::assert_eq!(expanded_again(&engine, &answer, &spec).await, document, "{name} on the {route}");
        }
    }
}

/// A String written as a value object holds the String the bare form holds,
/// so it is stored as the bare String and read back bare under the core
/// context.
#[tokio::test]
async fn core_strings_written_as_value_objects_store_and_read_back_as_the_bare_strings() {
    let engine = offline_engine();
    let as_value_objects = json!({
        "id": "urn:ngsi-ld:Thing:core-strings",
        "type": "Thing",
        "scope": [{"@value": "/Madrid"}, "/Fleet"],
        "temperature": {"type": "Property", "value": 21, "unitCode": {"@value": "CEL"}},
        "area": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "unitCode": {"@value": "MTR"}},
        "readings": {"type": "ListProperty", "valueList": [1, 2], "unitCode": {"@value": "CEL"}},
        "footprint": {"type": "GeoProperty", "value": point()}
    });
    pretty_assertions::assert_eq!(
        document_of(&expanded(&engine, &as_value_objects, &ContextSpec::none()).await),
        document_of(&expanded(&engine, &core_strings(), &ContextSpec::none()).await)
    );
    let stored = stored(&engine, "value-objects", as_value_objects, ContextSpec::none()).await;
    for (route, answer) in answers(&engine, &stored, &ContextSpec::none()).await {
        pretty_assertions::assert_eq!(
            strings_of(&answer.expect("the entity reads")),
            json!([["/Madrid", "/Fleet"], "CEL", "MTR", "CEL", point()]),
            "{route}"
        );
    }
}

/// One Scope compacts to the one value object, not an array of it.
#[tokio::test]
async fn a_single_scope_reads_back_as_one_value_object() {
    let engine = offline_engine();
    let entity = json!({"id": "urn:ngsi-ld:Thing:one-scope", "type": "Thing", "scope": "/Madrid"});
    let stored = stored(&engine, "one-scope", entity, ContextSpec::none()).await;
    for (name, spec) in defaulting_contexts() {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            pretty_assertions::assert_eq!(
                answer.expect("the entity reads")["scope"],
                json!({"@value": "/Madrid"}),
                "{name} on the {route}"
            );
        }
    }
}

/// A Temporal Evolution holding a unit code and the Null of a deleted
/// geometry reads under a default language, each String a value object.
#[tokio::test]
async fn a_temporal_evolution_reads_its_core_strings_under_a_default_language() {
    let engine = offline_engine();
    let core = |term: &str| format!("https://uri.etsi.org/ngsi-ld/{term}");
    let user = |term: &str| format!("https://uri.etsi.org/ngsi-ld/default-context/{term}");
    let expanded = json!([{
        "@id": "urn:ngsi-ld:Thing:evolution",
        "@type": [user("Thing")],
        (&*user("temperature").leak()): [{"@type": [core("Property")], (&*core("hasValue").leak()): [{"@value": 21}], (&*core("unitCode").leak()): [{"@value": "CEL"}]}],
        (&*user("area").leak()): [{"@type": [core("GeoProperty")], (&*core("hasValue").leak()): [{"@value": "urn:ngsi-ld:null"}]}]
    }]);
    let document = document_of(&expanded);
    let evolution = TemporalDocument::new(document, EntitySystemTimes::default(), IndexMap::new());
    let french = body_context(&json!({"@language": "fr"}));
    let compactor = engine.compactor(&french);
    let temporal = EntityCompactor::new(&compactor)
        .temporal(evolution, SysAttrsInclusion::Strip)
        .await
        .expect("the evolution reads");
    let instance = |attribute: &str| {
        let name: AttributeName = attribute.parse().expect("an attribute name");
        let instances = temporal.attrs.get(&name).map_or(&[][..], TemporalAttribute::instances);
        let [instance] = instances else {
            panic!("{attribute} holds one instance: {temporal:?}");
        };
        sonic_rs::to_string(&instance)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the instance renders")
    };
    pretty_assertions::assert_eq!(instance("temperature")["unitCode"], json!({"@value": "CEL"}));
    pretty_assertions::assert_eq!(instance("area")["value"], json!({"@value": "urn:ngsi-ld:null"}));
}
