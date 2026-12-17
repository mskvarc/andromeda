//! The NGSI-LD Strings the data types define where a Core term with no type
//! mapping holds them (`unitCode`, `scope`, the `entityIdSealed` of an
//! `ngsildproof` and the Scopes of a Scope history) read back under a context
//! with a default `@language` or `@direction`, beside the values a Property and
//! a `ListProperty` hold and the geometry a clause 4.7.2 string encodes.
//!
//! JSON-LD 1.1 API section 6.3.2 compacts an untagged string under a term with
//! no type mapping to the bare string only where neither a default language
//! nor a default direction is in force, and to `{"@value": ...}` otherwise, on
//! the term walk and on the processor route alike. Tables 5.2.4-1 and 5.2.5-1
//! type those members as Strings, which hold no language or direction, so the
//! compact model reads such a value object as its string and every answer
//! holds the bare string, under any context. A value is data, which keeps the
//! value object the context gives it (clause 4.6.4), and a geometry written as
//! a JSON string is held as the geometry it encodes, so it reads back as that
//! geometry object under any context.

use crate::{
    differential_tests::{
        corpus::{self, StoredDocument, written},
        json_literal_corpus::body_context,
        now,
        offline_engine,
        oracle::expanded,
        scope_history_document,
        state_of,
    },
    entity_compactor::{EntityCompactor, EntityRead},
    processor_fallback::{entity_through_processor, scope_history_through_processor, temporal_through_processor},
    state_reading::walk_entity,
    term_context::TermContext,
};
use andromeda_jsonld::{
    context_spec::ContextSpec,
    engine::{options::IdentifierCompaction, processor::JsonLdEngine},
};
use andromeda_ngsi_ld_entity::document::{EntityDocument, attribute_member::AttributeMember, instance_document::InstanceDocument};
use andromeda_ngsi_ld_lexicon::{attribute_name::AttributeName, entity_type_name::EntityTypeName, identifier::Identifier};
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::{temporal_attribute::TemporalAttribute, temporal_document::TemporalDocument, temporal_entity::TemporalEntity},
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use indexmap::IndexMap;
use serde::Serialize;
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
/// value object, and a Property and a `ListProperty` holding untagged
/// strings, written under the core context alone.
fn core_strings() -> Value {
    json!({
        "id": "urn:ngsi-ld:Thing:core-strings",
        "type": "Thing",
        "scope": ["/Madrid", "/Fleet"],
        "temperature": {"type": "Property", "value": 21, "unitCode": "CEL"},
        "area": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "unitCode": "MTR"},
        "readings": {"type": "ListProperty", "valueList": [1, 2], "unitCode": "CEL"},
        "footprint": {"type": "GeoProperty", "value": point()},
        "note": {"type": "Property", "value": "plain"},
        "tags": {"type": "ListProperty", "valueList": ["a", "b"]}
    })
}

/// An entity holding a Property sealed by the annex C.11 `ngsildproof`.
fn sealed() -> Value {
    json!({
        "id": "urn:ngsi-ld:Store:002",
        "type": "Store",
        "name": {
            "type": "Property",
            "value": "Checkpoint Markt",
            "ngsildproof": {
                "type": "Property",
                "entityIdSealed": "urn:ngsi-ld:Store:002",
                "entityTypeSealed": "Store",
                "value": {
                    "type": "DataIntegrityProof",
                    "created": "2025-01-27T21:02:24Z",
                    "verificationMethod": "https://example.edu/issuers/565049#z6MkwXG2WjeQnN",
                    "cryptosuite": "eddsa-rdfc-2022",
                    "proofPurpose": "assertionMethod",
                    "proofValue": "z3XrH3diVCqpVHXkE7WbnictqyQCkJBGTx"
                }
            }
        }
    })
}

/// The stored document `entity` written under `spec` is.
async fn stored(engine: &JsonLdEngine, name: &'static str, entity: Value, spec: ContextSpec) -> StoredDocument {
    corpus::stamped(engine, vec![written(name, entity, spec)])
        .await
        .pop()
        .expect("one stored document")
}

/// `answer` as the JSON it renders to.
fn rendered<T: Serialize + ?Sized>(answer: &T) -> Value {
    sonic_rs::to_string(answer)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the answer renders")
}

/// The answer each route of the read path gives for `stored` under `spec`,
/// rendered, beside the route's name.
async fn answers(engine: &JsonLdEngine, stored: &StoredDocument, spec: &ContextSpec) -> Vec<(&'static str, Result<Value, String>)> {
    let state = state_of(&stored.expanded);
    let compactor = engine.compactor(spec);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    vec![
        (
            "walk",
            walk_entity(&terms, &state, None, SysAttrsInclusion::Strip)
                .map(|entity| rendered(&entity))
                .map_err(|error| format!("{error:?}")),
        ),
        (
            "processor",
            entity_through_processor(&compactor, &terms, &state, None, SysAttrsInclusion::Strip)
                .await
                .map(|entity| rendered(&entity))
                .map_err(|error| error.to_string()),
        ),
        (
            "read",
            EntityCompactor::new(&compactor)
                .entity(&state, &read)
                .await
                .map(|entity| rendered(&entity))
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

/// The values of an answer that hold untagged strings: the Property's value
/// and the `ListProperty`'s `valueList`.
fn values_of(answer: &Value) -> Value {
    json!([answer["note"]["value"], answer["tags"]["valueList"]])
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

/// Tables 5.2.4-1 and 5.2.5-1: under a default language or direction every
/// Core String reads back as the bare string, on every route alike, and the
/// geometry a string encodes as the geometry object.
#[tokio::test]
async fn core_strings_read_back_bare_under_a_default_language_or_direction() {
    let engine = offline_engine();
    let stored = stored(&engine, "core-strings", core_strings(), ContextSpec::none()).await;
    let expected = json!([["/Madrid", "/Fleet"], "CEL", "MTR", "CEL", point()]);
    for (name, spec) in defaulting_contexts() {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            let answer = answer.unwrap_or_else(|error| panic!("{name} on the {route}: {error}"));
            pretty_assertions::assert_eq!(strings_of(&answer), expected, "{name} on the {route}");
        }
    }
}

/// Clause 4.6.4 with JSON-LD 1.1 API section 6.3.2: a value is data, so under
/// a default language or direction an untagged string a Property or a
/// `ListProperty` holds keeps the value object that says it is untagged, on
/// every route alike.
#[tokio::test]
async fn values_holding_untagged_strings_read_back_as_value_objects_under_a_default_language_or_direction() {
    let engine = offline_engine();
    let stored = stored(&engine, "core-strings", core_strings(), ContextSpec::none()).await;
    let expected = json!([{"@value": "plain"}, [{"@value": "a"}, {"@value": "b"}]]);
    for (name, spec) in defaulting_contexts() {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            let answer = answer.unwrap_or_else(|error| panic!("{name} on the {route}: {error}"));
            pretty_assertions::assert_eq!(values_of(&answer), expected, "{name} on the {route}");
        }
    }
}

/// Under the core context, which sets no default language, the Strings and
/// the values compact bare.
#[tokio::test]
async fn core_strings_and_values_read_back_bare_under_the_core_context() {
    let engine = offline_engine();
    let stored = stored(&engine, "core-strings", core_strings(), ContextSpec::none()).await;
    for spec in [ContextSpec::none(), ContextSpec::core_only()] {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            let answer = answer.expect("the entity reads");
            pretty_assertions::assert_eq!(strings_of(&answer), json!([["/Madrid", "/Fleet"], "CEL", "MTR", "CEL", point()]), "{route}");
            pretty_assertions::assert_eq!(values_of(&answer), json!(["plain", ["a", "b"]]), "{route}");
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
        "footprint": {"type": "GeoProperty", "value": point()},
        "note": {"type": "Property", "value": "plain"},
        "tags": {"type": "ListProperty", "valueList": ["a", "b"]}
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

/// Clause 4.18: one Scope reads back as the one bare string, not an array of
/// it, under a default language or direction.
#[tokio::test]
async fn a_single_scope_reads_back_as_one_bare_string() {
    let engine = offline_engine();
    let entity = json!({"id": "urn:ngsi-ld:Thing:one-scope", "type": "Thing", "scope": "/Madrid"});
    let stored = stored(&engine, "one-scope", entity, ContextSpec::none()).await;
    for (name, spec) in defaulting_contexts() {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            pretty_assertions::assert_eq!(answer.expect("the entity reads")["scope"], json!("/Madrid"), "{name} on the {route}");
        }
    }
}

/// Clause 4.5.2.2 with annex C.11: `entityIdSealed` is the identifier of the
/// sealed Entity, a String, so it reads back as the bare identifier under a
/// default language or direction. The Core `ngsildproof` term carries a
/// scoped context, which the walk leaves to the processor, so the entity is
/// read on the processor route.
#[tokio::test]
async fn an_identifier_seal_reads_back_bare_under_a_default_language_or_direction() {
    let engine = offline_engine();
    let stored = stored(&engine, "sealed", sealed(), ContextSpec::none()).await;
    for (name, spec) in defaulting_contexts().into_iter().chain([("core", ContextSpec::none())]) {
        for (route, answer) in answers(&engine, &stored, &spec).await {
            if route == "walk" {
                continue;
            }
            let answer = answer.unwrap_or_else(|error| panic!("{name} on the {route}: {error}"));
            pretty_assertions::assert_eq!(
                answer["name"]["ngsildproof"]["entityIdSealed"],
                json!("urn:ngsi-ld:Store:002"),
                "{name} on the {route}"
            );
        }
    }
}

/// The value each instance of a Scope history holds, rendered.
fn history_values(history: &TemporalAttribute) -> Vec<Value> {
    history.instances().iter().map(|instance| rendered(instance)["value"].clone()).collect()
}

/// Clause 4.5.6 with Table 5.2.4-1: each value of a Scope history is a Scope,
/// a String, so it reads back as the bare string under a default language or
/// direction, on the walk and on the processor route, the Null of the deleted
/// Scope included.
#[tokio::test]
async fn a_scope_history_reads_back_bare_under_a_default_language_or_direction() {
    let engine = offline_engine();
    let document = scope_history_document();
    let expected = vec![json!("/Madrid/Gardens"), json!("urn:ngsi-ld:null")];
    for (name, spec) in defaulting_contexts() {
        let compactor = engine.compactor(&spec);
        let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
        let walked = EntityCompactor::new(&compactor)
            .scope_history(&document)
            .await
            .expect("the walk compacts the history")
            .expect("the document holds a Scope history");
        pretty_assertions::assert_eq!(history_values(&walked), expected, "{name} on the walk");
        let processed = scope_history_through_processor(&compactor, &terms, &document)
            .await
            .expect("the processor compacts the history")
            .expect("the document holds a Scope history");
        pretty_assertions::assert_eq!(history_values(&processed), expected, "{name} on the processor");
    }
}

/// The attribute named `name` holding the expanded instances `instances`.
fn instances_of(name: &str, instances: &[Value]) -> (AttributeName, AttributeMember) {
    let name: AttributeName = name.parse().expect("an attribute name");
    let documents = instances
        .iter()
        .map(|instance| InstanceDocument::from_slice(&name, &sonic_rs::to_vec(instance).expect("the instance renders")).expect("the instance decodes"))
        .collect();
    (name, AttributeMember::Instances(documents))
}

/// A Temporal Evolution holding a unit code, the Null of a deleted geometry
/// and a Scope history whose instance holds the two Scopes in force, as the
/// temporal store assembles it.
fn evolution_document() -> EntityDocument {
    let temperature = json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 21}],
        "https://uri.etsi.org/ngsi-ld/unitCode": [{"@value": "CEL"}]
    });
    let area = json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/GeoProperty"],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "urn:ngsi-ld:null"}]
    });
    let scopes = json!({
        "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": "/Madrid"}, {"@value": "/Fleet"}],
        "https://uri.etsi.org/ngsi-ld/createdAt": [{"@type": "https://uri.etsi.org/ngsi-ld/DateTime", "@value": "2025-01-01T00:00:01Z"}]
    });
    EntityDocument::new(
        Some("urn:ngsi-ld:Thing:evolution".parse::<Identifier>().expect("an identifier")),
        vec![
            "https://uri.etsi.org/ngsi-ld/default-context/Thing"
                .parse::<EntityTypeName>()
                .expect("a type name"),
        ],
        None,
        None,
        IndexMap::from([
            instances_of("https://uri.etsi.org/ngsi-ld/default-context/temperature", &[temperature]),
            instances_of("https://uri.etsi.org/ngsi-ld/default-context/area", &[area]),
            instances_of("https://uri.etsi.org/ngsi-ld/scope", &[scopes]),
        ]),
    )
}

/// The one instance of the attribute `attribute` of `temporal`, rendered.
fn only_instance(temporal: &TemporalEntity, attribute: &str) -> Value {
    let name: AttributeName = attribute.parse().expect("an attribute name");
    let instances = temporal.attrs.get(&name).map_or(&[][..], TemporalAttribute::instances);
    let [instance] = instances else {
        panic!("{attribute} holds one instance: {temporal:?}");
    };
    rendered(instance)
}

/// A Temporal Evolution read under a default language holds its unit code
/// and each Scope of its Scope history as the bare string, on the walk and on
/// the processor route, while the value of a deleted geometry, data, keeps the
/// value object.
#[tokio::test]
async fn a_temporal_evolution_reads_its_core_strings_bare_under_a_default_language() {
    let engine = offline_engine();
    let french = body_context(&json!({"@language": "fr"}));
    let compactor = engine.compactor(&french);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let walked = EntityCompactor::new(&compactor)
        .temporal(
            TemporalDocument::new(evolution_document(), EntitySystemTimes::default(), IndexMap::new()),
            SysAttrsInclusion::Include,
        )
        .await
        .expect("the walk compacts the evolution");
    let processed = temporal_through_processor(&compactor, &terms, &evolution_document())
        .await
        .expect("the processor compacts the evolution");
    for (route, temporal) in [("walk", walked), ("processor", processed)] {
        pretty_assertions::assert_eq!(only_instance(&temporal, "temperature")["unitCode"], json!("CEL"), "{route}");
        pretty_assertions::assert_eq!(only_instance(&temporal, "area")["value"], json!({"@value": "urn:ngsi-ld:null"}), "{route}");
        let history = temporal.scope.as_ref().unwrap_or_else(|| panic!("a Scope history on the {route}"));
        pretty_assertions::assert_eq!(history_values(history), [json!(["/Madrid", "/Fleet"])], "{route}");
    }
}
