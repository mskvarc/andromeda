//! An entity stored from a member written under a user term for a core term
//! reads back, under the same `@context`, as an answer the JSON-LD processor
//! expands to the stored entity again.
//!
//! Clause 5.5.7 gives the Core @context absolute precedence in compaction: a
//! member whose IRI is a core term's is written under the core term with the
//! core term's definition, whatever other term the read's context defines for
//! that IRI, and a client expanding the answer under the same context reads
//! that key as the core term. Each row writes one core member under a term
//! `t` of one definition kind, stores what the processor expands it to,
//! reads it back on the walk and through the processor, and expands the
//! answer again.

use crate::{
    differential_tests::{json_literal_corpus::body_context, now, offline_engine, state_of},
    entity_compactor::{EntityCompactor, EntityRead},
    processor_fallback::entity_through_processor,
    state_reading::walk_entity,
    term_context::TermContext,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{expanded_document_text::expanded_document_text, options::IdentifierCompaction, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_entity::{document::EntityDocument, entity_state::EntityState};
use andromeda_ngsi_ld_lexicon::time::system_instant::SystemInstant;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::{TimeZone, Utc};
use sonic_rs::{Value, json};

/// The NGSI-LD core vocabulary every core IRI below starts with.
const NGSI: &str = "https://uri.etsi.org/ngsi-ld/";

/// The definition kinds of the term `t`, by name, as a definition for `iri`.
fn kinds(iri: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("plain", json!({"t": iri})),
        ("json", json!({"t": {"@id": iri, "@type": "@json"}})),
        ("json-set", json!({"t": {"@id": iri, "@type": "@json", "@container": "@set"}})),
        ("datatype", json!({"t": {"@id": iri, "@type": "https://example.org/Celsius"}})),
        ("language", json!({"t": {"@id": iri, "@language": "fr"}})),
        ("direction", json!({"t": {"@id": iri, "@direction": "rtl"}})),
        ("id", json!({"t": {"@id": iri, "@type": "@id"}})),
        ("vocab", json!({"t": {"@id": iri, "@type": "@vocab"}})),
        ("none", json!({"t": {"@id": iri, "@type": "@none"}})),
        ("set", json!({"t": {"@id": iri, "@container": "@set"}})),
        ("c-language", json!({"t": {"@id": iri, "@container": "@language"}})),
        ("c-list", json!({"t": {"@id": iri, "@container": "@list"}})),
        ("c-index", json!({"t": {"@id": iri, "@container": "@index"}})),
        ("c-id", json!({"t": {"@id": iri, "@container": "@id"}})),
        ("c-type", json!({"t": {"@id": iri, "@container": "@type"}})),
        ("c-graph", json!({"t": {"@id": iri, "@container": "@graph"}})),
        ("scoped", json!({"t": {"@id": iri, "@context": {"x": "https://example.org/x"}}})),
        ("nest", json!({"t": {"@id": iri, "@nest": "@nest"}})),
        ("language-null", json!({"@language": "fr", "t": {"@id": iri, "@language": null}})),
        ("direction-null", json!({"@direction": "rtl", "t": {"@id": iri, "@direction": null}})),
    ]
}

/// The members written, each as its core name, its IRI, the attribute
/// holding it beside `t`, and the values written.
fn members() -> Vec<(&'static str, String, Value, Vec<Value>)> {
    let property = json!({"type": "Property", "value": 1});
    vec![
        (
            "value",
            format!("{NGSI}hasValue"),
            json!({"type": "Property"}),
            vec![
                json!([1]),
                json!({"code": "a"}),
                json!("bonjour"),
                json!(21),
                json!("urn:x"),
                json!([1, 2]),
                json!({"en": "hello", "fr": "bonjour"}),
                json!({"urn:a": {"https://example.org/p": 1}}),
                json!({"https://example.org/T": "urn:a"}),
                json!({"x": 1}),
            ],
        ),
        (
            "json",
            format!("{NGSI}hasJSON"),
            json!({"type": "JsonProperty"}),
            vec![json!([1]), json!({"code": "a"})],
        ),
        (
            "object",
            format!("{NGSI}hasObject"),
            json!({"type": "Relationship"}),
            vec![json!("urn:x"), json!("Building")],
        ),
        ("vocab", format!("{NGSI}hasVocab"), json!({"type": "VocabProperty"}), vec![json!("Celsius")]),
        (
            "languageMap",
            format!("{NGSI}hasLanguageMap"),
            json!({"type": "LanguageProperty"}),
            vec![json!({"fr": "bonjour"})],
        ),
        ("valueList", format!("{NGSI}hasValueList"), json!({"type": "ListProperty"}), vec![json!([1, 2])]),
        ("observedAt", format!("{NGSI}observedAt"), property.clone(), vec![json!("2020-01-01T00:00:00Z")]),
        ("unitCode", format!("{NGSI}unitCode"), property.clone(), vec![json!("CEL")]),
        ("datasetId", format!("{NGSI}datasetId"), property, vec![json!("urn:x")]),
    ]
}

/// What the processor stores of `entity` under `spec`: its expansion, as the
/// written document it decodes into; `None` when the processor refuses it.
async fn stored(engine: &JsonLdEngine, entity: &Value, spec: &ContextSpec) -> Option<(Value, EntityDocument)> {
    let context = engine.expansion_context(spec).await.expect("the context processes");
    let expanded = expanded_document_text(context.expand_text(engine, entity.to_string().as_bytes()).await.ok()?);
    let document = EntityDocument::from_slice(expanded.as_bytes()).ok()?;
    Some((sonic_rs::from_str(&expanded).expect("an expanded document is JSON"), document))
}

/// What the processor stores of `entity` under `written_under`, and the
/// answers a read of it under `spec` gives on the walk, through the processor
/// and through the entity compactor; `None` when the processor stores nothing.
async fn read_back(
    engine: &JsonLdEngine,
    entity: &Value,
    written_under: &ContextSpec,
    spec: &ContextSpec,
) -> Option<(EntityDocument, [(&'static str, Result<Entity, String>); 3])> {
    let stamped_at = SystemInstant::new(Utc.with_ymd_and_hms(2025, 6, 1, 8, 30, 15).single().expect("a valid instant"));
    let (expanded, document) = stored(engine, entity, written_under).await?;
    let mut state = EntityState::from_slice(&sonic_rs::to_vec(&expanded).expect("the expansion renders")).ok()?;
    state.settle(None, stamped_at);
    let state = state_of(
        &sonic_rs::to_string(&state)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the state renders"),
    );
    let compactor = engine.compactor(spec);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let answers = [
        (
            "walk",
            walk_entity(&terms, &state, None, SysAttrsInclusion::Strip).map_err(|error| format!("{error:?}")),
        ),
        (
            "processor",
            entity_through_processor(&compactor, &terms, &state, None, SysAttrsInclusion::Strip)
                .await
                .map_err(|error| error.to_string()),
        ),
        (
            "read",
            EntityCompactor::new(&compactor).entity(&state, &read).await.map_err(|error| error.to_string()),
        ),
    ];
    Some((document, answers))
}

/// The routes on which `entity`, stored as the processor expands it under
/// `written_under` and read back under `spec`, gives an answer that does not
/// expand under `spec` to the stored entity again, each with what it gave;
/// `None` when the processor stores nothing.
async fn failed_routes(engine: &JsonLdEngine, entity: &Value, written_under: &ContextSpec, spec: &ContextSpec) -> Option<Vec<String>> {
    let (document, answers) = read_back(engine, entity, written_under, spec).await?;
    let mut failed = Vec::new();
    for (route, answer) in answers {
        let again = match &answer {
            Ok(answer) => expanded_again(engine, answer, spec).await,
            Err(error) => Err(error.clone()),
        };
        if again.as_ref() != Ok(&document) {
            failed.push(format!("{route}: {again:?}"));
        }
    }
    Some(failed)
}

/// The written document `answer` expands to under `spec`.
async fn expanded_again(engine: &JsonLdEngine, answer: &Entity, spec: &ContextSpec) -> Result<EntityDocument, String> {
    let context = engine.expansion_context(spec).await.expect("the context processes");
    let text = sonic_rs::to_vec(answer).expect("the answer renders");
    let expanded = context.expand_text(engine, &text).await.map_err(|error| error.to_string())?;
    EntityDocument::from_slice(expanded_document_text(expanded).as_bytes()).map_err(|error| error.to_string())
}

/// An answer is compacted under the Core terms for core IRIs, so the compact
/// entity read back from it, on either route, holds no member as written for
/// the processor, whatever terms the read's context redefines: a response
/// never carries a member in the shape a user term gives it.
#[tokio::test]
async fn an_answer_under_a_context_redefining_core_terms_holds_no_member_as_written() {
    let engine = offline_engine();
    let spec = body_context(&json!({
        "v": {"@id": format!("{NGSI}hasValue"), "@type": "@json", "@container": "@set"},
        "o": {"@id": format!("{NGSI}hasObject"), "@container": "@index"},
        "at": {"@id": format!("{NGSI}observedAt"), "@language": "fr"}
    }));
    let entity = json!({
        "id": "urn:ngsi-ld:Thing:answer",
        "type": "Thing",
        "p": {"type": "Property", "value": {"@value": [1], "@type": "@json"}, "observedAt": "2020-01-01T00:00:00Z"},
        "r": {"type": "Relationship", "object": "urn:x"}
    });
    let (expanded, _) = stored(&engine, &entity, &ContextSpec::none()).await.expect("the entity is stored");
    let state = state_of(&expanded);
    let compactor = engine.compactor(&spec);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let walked = walk_entity(&terms, &state, None, SysAttrsInclusion::Strip).expect("the walk reads the entity");
    let processed = entity_through_processor(&compactor, &terms, &state, None, SysAttrsInclusion::Strip)
        .await
        .expect("the processor reads the entity");
    for answer in [walked, processed] {
        assert!(answer.redefined.is_empty(), "{answer:?}");
        for (_, member) in answer.attribute_members() {
            for instance in member.instances() {
                assert!(instance.common().redefined.is_empty() && instance.held_value().is_none(), "{instance:?}");
            }
        }
    }
}

#[tokio::test]
async fn every_member_under_a_user_term_for_a_core_term_reads_back_as_an_answer_expanding_to_the_stored_entity() {
    let engine = offline_engine();
    let mut alias_failures = Vec::new();
    let mut core_failures = Vec::new();
    let mut stored_rows = 0_usize;
    for (core, iri, attribute, values) in members() {
        for (kind, context) in kinds(&iri) {
            let spec = body_context(&context);
            for value in &values {
                let mut written = attribute.clone();
                written["t"] = value.clone();
                let entity = json!({"id": "urn:ngsi-ld:Thing:read", "type": "Thing", "a": written});
                let Some(failed) = failed_routes(&engine, &entity, &spec, &spec).await else {
                    continue;
                };
                stored_rows += 1;
                if failed.is_empty() {
                    continue;
                }
                let mut as_core = attribute.clone();
                as_core[core] = value.clone();
                let core_entity = json!({"id": "urn:ngsi-ld:Thing:read", "type": "Thing", "a": as_core});
                let label = format!("{core} {kind} {value}");
                match failed_routes(&engine, &core_entity, &ContextSpec::none(), &spec).await {
                    Some(core_failed) if !core_failed.is_empty() => core_failures.push(label),
                    Some(_) | None => alias_failures.push(format!("{label}: {}", failed.join("; "))),
                }
            }
        }
    }
    assert!(alias_failures.is_empty(), "{}", alias_failures.join("\n"));
    pretty_assertions::assert_eq!(stored_rows, 219);
    assert!(core_failures.is_empty(), "{}", core_failures.join("\n"));
}

/// The Core @context defines the prefix `ngsi-ld` for the Core IRI, which
/// begins the identifier a term typed `@vocab` expands against the Core
/// vocabulary mapping. An `object` and a `datasetId` are valid URIs (Table
/// 5.2.6-1) and a node reference inside a value keeps its content (clause
/// 4.6.4), so each reads back as the URI it expanded to, under the Core
/// @context and under the @context that wrote it alike.
#[tokio::test]
async fn an_identifier_expanded_against_the_core_vocabulary_mapping_reads_back_as_the_uri_it_expanded_to() {
    let engine = offline_engine();
    for (iri, attribute, member, written, expected) in [
        (
            format!("{NGSI}hasValue"),
            json!({"type": "Property"}),
            "value",
            "Celsius",
            json!({"id": "https://uri.etsi.org/ngsi-ld/default-context/Celsius"}),
        ),
        (
            format!("{NGSI}hasObject"),
            json!({"type": "Relationship"}),
            "object",
            "Building",
            json!("https://uri.etsi.org/ngsi-ld/default-context/Building"),
        ),
        (
            format!("{NGSI}datasetId"),
            json!({"type": "Property", "value": 1}),
            "datasetId",
            "x",
            json!("https://uri.etsi.org/ngsi-ld/default-context/x"),
        ),
    ] {
        let context = json!({"t": {"@id": iri, "@type": "@vocab"}});
        let mut written_attribute = attribute;
        written_attribute["t"] = json!(written);
        let entity = json!({"id": "urn:ngsi-ld:Thing:read", "type": "Thing", "a": written_attribute});
        for spec in [ContextSpec::none(), body_context(&context)] {
            let (_, answers) = read_back(&engine, &entity, &body_context(&context), &spec).await.expect("the entity is stored");
            for (route, answer) in answers {
                let answer = sonic_rs::to_string(&answer.expect(route))
                    .and_then(|text| sonic_rs::from_str::<Value>(&text))
                    .expect("the answer renders");
                pretty_assertions::assert_eq!(&answer["a"][member], &expected, "{route}, {member} under {spec:?}");
            }
        }
    }
}

/// A term for `hasValue` that sets the @context's default `@language` or
/// `@direction` to `null` stores an untagged string. Read under that @context,
/// the string is written under `value`, which takes the default, so Value
/// Compaction (JSON-LD 1.1 API section 6.3) keeps it a value object; under the
/// Core @context, which sets no default, it reads as the plain string.
#[tokio::test]
async fn an_untagged_string_reads_back_as_a_value_object_under_a_context_default() {
    let engine = offline_engine();
    let iri = format!("{NGSI}hasValue");
    for context in [
        json!({"@language": "fr", "t": {"@id": iri, "@language": null}}),
        json!({"@direction": "rtl", "t": {"@id": iri, "@direction": null}}),
    ] {
        let entity = json!({"id": "urn:ngsi-ld:Thing:read", "type": "Thing", "a": {"type": "Property", "t": "bonjour"}});
        for (spec, expected) in [(ContextSpec::none(), json!("bonjour")), (body_context(&context), json!({"@value": "bonjour"}))] {
            let (_, answers) = read_back(&engine, &entity, &body_context(&context), &spec).await.expect("the entity is stored");
            for (route, answer) in answers {
                let answer = sonic_rs::to_string(&answer.expect(route))
                    .and_then(|text| sonic_rs::from_str::<Value>(&text))
                    .expect("the answer renders");
                pretty_assertions::assert_eq!(&answer["a"]["value"], &expected, "{route} under {spec:?}");
            }
        }
    }
}
