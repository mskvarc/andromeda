//! A page walked with the terms its request remembers, held to each entity
//! walked alone and to the processor.
//!
//! The request contexts are the differential ones and four more that make
//! term selection turn on the shape of a value: aliases of `hasValue` by
//! datatype, language and `@json`, a `@vocab`-typed alias of `hasObject` with
//! terms that a Relationship object and an `objectType` can be, a language
//! alias of `hasLanguageMap` under a default language, and a term named like
//! the `urn` scheme, under which every URN is an IRI confused with a prefix.

use crate::{
    compacted::Compacted,
    differential_tests::{
        contexts::{Decision, TestContext, body, test_contexts},
        now,
        offline_engine,
        oracle,
        page_corpus::{TERM_ROUTE, page_documents},
        rendered,
        state_of,
    },
    entity_compactor::{EntityCompactor, EntityRead},
    state_reading::walk_entity,
    term_context::TermContext,
    walk::Walk,
};
use andromeda_jsonld::engine::options::IdentifierCompaction;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::json;
use std::sync::Arc;

/// `hasValue`.
const HAS_VALUE: &str = "https://uri.etsi.org/ngsi-ld/hasValue";

/// The contexts that make term selection turn on the shape of a value.
fn selection_contexts() -> Vec<TestContext> {
    vec![
        body(
            "value-shapes",
            Decision::Walk,
            &json!({
                "vt": HAS_VALUE,
                "vd": {"@id": HAS_VALUE, "@type": "https://uri.etsi.org/ngsi-ld/DateTime"},
                "ven": {"@id": HAS_VALUE, "@language": "en"},
                "vj": {"@id": HAS_VALUE, "@type": "@json"},
                "vr": {"@id": HAS_VALUE, "@type": "@id"}
            }),
        ),
        body(
            "reference-shapes",
            Decision::Walk,
            &json!({
                "objVocab": {"@id": "https://uri.etsi.org/ngsi-ld/hasObject", "@type": "@vocab"},
                "RouteA": TERM_ROUTE,
                "Route": "https://uri.etsi.org/ngsi-ld/default-context/Route",
                "GtfsRoute": "https://uri.etsi.org/ngsi-ld/default-context/GtfsRoute"
            }),
        ),
        body(
            "language-terms",
            Decision::Walk,
            &json!({"@language": "sk", "nameEn": {"@id": "https://uri.etsi.org/ngsi-ld/hasLanguageMap", "@language": "en"}}),
        ),
        body("scheme-term", Decision::Processor, &json!({"urn": "https://example.org/urn#"})),
    ]
}

/// What walking `state` gives: the rendered compact entity, or why the walk
/// gave none.
fn walked(terms: &TermContext, state: &EntityState, sys_attrs: SysAttrsInclusion) -> Result<String, String> {
    rendered(walk_entity(terms, state, None, sys_attrs).map_err(|error| error.to_string()))
}

#[tokio::test]
async fn a_page_walked_with_remembered_terms_matches_each_entity_walked_alone() {
    let engine = offline_engine();
    let page: Vec<EntityState> = page_documents(&engine).await.iter().map(|document| state_of(&document.expanded)).collect();
    let mut walked_by_remembered_terms = 0_usize;
    for context in test_contexts().into_iter().chain(selection_contexts()) {
        let processed = engine.compactor(&context.spec).processed_context().await.expect("the context processes");
        for sys_attrs in [SysAttrsInclusion::Include, SysAttrsInclusion::Strip] {
            let alone: Vec<_> = page
                .iter()
                .map(|state| walked(&TermContext::new(Arc::clone(&processed), IdentifierCompaction::Whole), state, sys_attrs))
                .collect();
            let forwards_terms = TermContext::new(Arc::clone(&processed), IdentifierCompaction::Whole);
            let forwards: Vec<_> = page.iter().map(|state| walked(&forwards_terms, state, sys_attrs)).collect();
            let backwards_terms = TermContext::new(Arc::clone(&processed), IdentifierCompaction::Whole);
            let mut backwards: Vec<_> = page.iter().rev().map(|state| walked(&backwards_terms, state, sys_attrs)).collect();
            backwards.reverse();
            for (index, expected) in alone.iter().enumerate() {
                pretty_assertions::assert_eq!(forwards.get(index), Some(expected), "entity {index} under {} with {sys_attrs:?}", context.name);
                pretty_assertions::assert_eq!(backwards.get(index), Some(expected), "entity {index} under {} with {sys_attrs:?}", context.name);
                walked_by_remembered_terms += usize::from(expected.is_ok());
            }
        }
    }
    assert!(walked_by_remembered_terms > 800, "only {walked_by_remembered_terms} entities were walked");
}

#[tokio::test]
async fn a_page_compacts_as_the_processor_compacts_it_under_every_context() {
    let engine = offline_engine();
    let page = page_documents(&engine).await;
    let mut compared = 0_usize;
    for context in test_contexts().into_iter().chain(selection_contexts()) {
        let compactor = engine.compactor(&context.spec);
        let typed = EntityCompactor::new(&compactor);
        for sys_attrs in [SysAttrsInclusion::Include, SysAttrsInclusion::Strip] {
            let read = EntityRead {
                id_override: None,
                sys_attrs,
                now: now(),
            };
            for (index, document) in page.iter().enumerate() {
                let expected = rendered(oracle::processor_entity(&compactor, &document.expanded, None, sys_attrs, now()).await);
                let actual = rendered(typed.entity(&state_of(&document.expanded), &read).await.map_err(|error| error.to_string()));
                pretty_assertions::assert_eq!(actual, expected, "{} {index} under {} with {sys_attrs:?}", document.name, context.name);
                compared += 1;
            }
        }
    }
    assert!(compared > 1000, "only {compared} comparisons ran");
}

/// Under `reference-shapes` a Relationship whose object is the IRI of a term
/// is written under the core `object` as every other object is: clause 5.5.7
/// gives the Core @context absolute precedence in compaction, so the
/// `@vocab`-typed alias of `hasObject` the context defines, which JSON-LD 1.1
/// API section 6.2.2 would prefer for such a node, is never selected.
#[tokio::test]
async fn a_relationship_object_that_is_a_term_is_written_under_the_core_object_within_the_page() {
    let engine = offline_engine();
    let page: Vec<EntityState> = page_documents(&engine).await.iter().map(|document| state_of(&document.expanded)).collect();
    let context = selection_contexts()
        .into_iter()
        .find(|context| context.name == "reference-shapes")
        .expect("the reference-shapes context");
    let terms = TermContext::new(
        engine.compactor(&context.spec).processed_context().await.expect("the context processes"),
        IdentifierCompaction::Whole,
    );
    let object_keys: Vec<Vec<String>> = page
        .iter()
        .take(6)
        .map(|state| {
            let tree = Walk::new(&terms)
                .compact_state(state, SysAttrsInclusion::Strip)
                .expect("the walk decides the context");
            let Some(Compacted::Object(relationship)) = tree.get("refRoute") else {
                panic!("every Vehicle has a refRoute");
            };
            relationship
                .iter()
                .map(|(key, _)| key.to_string())
                .filter(|key| key.starts_with("obj"))
                .collect()
        })
        .collect();
    pretty_assertions::assert_eq!(
        object_keys,
        vec![
            vec!["object".to_owned()],
            vec!["object".to_owned()],
            vec!["object".to_owned(), "objectType".to_owned()],
            vec!["object".to_owned()],
            vec!["object".to_owned(), "objectType".to_owned()],
            vec!["object".to_owned()],
        ]
    );
}
