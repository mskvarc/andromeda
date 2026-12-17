//! The JSON literals of a Temporal Evolution read back as written, from the
//! walk and through the processor.
//!
//! Each instance of a `JsonProperty` in a Temporal Evolution carries its own
//! `json`, which clauses 4.5.24.2 and 4.6.4 return as written whichever route
//! compacts the document.

use crate::{
    differential_tests::{
        contexts::{index_container_terms, nest_terms},
        json_literal_corpus::{array_literals, body_context, other_literals},
        offline_engine,
    },
    entity_compactor::EntityCompactor,
    processor_fallback::temporal_through_processor,
    term_context::TermContext,
    walk::Walk,
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::options::IdentifierCompaction};
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_model::{
    entity_system_times::EntitySystemTimes,
    temporal::{temporal_document::TemporalDocument, temporal_entity::TemporalEntity},
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use indexmap::IndexMap;
use sonic_rs::{Value, json};

/// The NGSI-LD core namespace.
const NGSI_LD: &str = "https://uri.etsi.org/ngsi-ld/";

/// The default-context namespace.
const DEFAULT_CONTEXT: &str = "https://uri.etsi.org/ngsi-ld/default-context/";

/// Every literal one instance each holds, in instance order.
fn literals() -> Vec<Value> {
    array_literals().into_iter().chain(other_literals()).collect()
}

/// The expanded Temporal Evolution of `tickets`, one `JsonProperty` instance
/// per literal, beside a `speed` Property.
fn temporal_json_literals() -> EntityDocument {
    let instances: Vec<Value> = literals()
        .into_iter()
        .enumerate()
        .map(|(index, literal)| {
            json!({
                "@type": [format!("{NGSI_LD}JsonProperty")],
                (&*format!("{NGSI_LD}hasJSON").leak()): [{"@type": "@json", "@value": literal}],
                (&*format!("{NGSI_LD}instanceId").leak()): [{"@id": format!("urn:ngsi-ld:attribute:instance:json-{index}")}]
            })
        })
        .collect();
    let document = json!([{
        "@id": "urn:ngsi-ld:Thing:temporal-json",
        "@type": [format!("{DEFAULT_CONTEXT}Thing")],
        (&*format!("{DEFAULT_CONTEXT}tickets").leak()): instances,
        (&*format!("{DEFAULT_CONTEXT}speed").leak()): [{"@type": [format!("{NGSI_LD}Property")], (&*format!("{NGSI_LD}hasValue").leak()): [{"@value": 1}]}]
    }]);
    EntityDocument::from_slice(&sonic_rs::to_vec(&document).expect("the document renders")).expect("the canonical codec reads the document")
}

/// The `json` of every `tickets` instance `evolution` holds, rendered.
fn tickets_json(evolution: &TemporalEntity) -> Vec<Value> {
    let (_, tickets) = evolution
        .attrs
        .iter()
        .find(|(name, _)| name.as_str() == "tickets")
        .unwrap_or_else(|| panic!("the evolution holds tickets: {evolution:?}"));
    tickets
        .instances()
        .iter()
        .map(|instance| {
            sonic_rs::to_string(&instance)
                .and_then(|text| sonic_rs::from_str::<Value>(&text))
                .expect("the instance renders")["json"]
                .clone()
        })
        .collect()
}

/// Under the core context the walk compacts the document itself; under a
/// context with `@nest` or an `@index` container for `speed` it leaves it to
/// the processor. Through either route, and through the processor route
/// under every context, every instance's `json` reads back as written.
#[tokio::test]
async fn every_json_literal_of_a_temporal_evolution_reads_back_as_written_on_both_routes() {
    let engine = offline_engine();
    let document = temporal_json_literals();
    for (name, spec, walked) in [
        ("core-only", ContextSpec::core_only(), true),
        ("nest", body_context(&nest_terms()), false),
        ("index-container", body_context(&index_container_terms()), false),
    ] {
        let compactor = engine.compactor(&spec);
        let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
        pretty_assertions::assert_eq!(Walk::new(&terms).compact_document(&document).is_ok(), walked, "{name}");
        let evolution = TemporalDocument::new(document.clone(), EntitySystemTimes::default(), IndexMap::new());
        let read = EntityCompactor::new(&compactor)
            .temporal(evolution, SysAttrsInclusion::Strip)
            .await
            .expect("the evolution compacts");
        pretty_assertions::assert_eq!(tickets_json(&read), literals(), "{name}");
        let processed = temporal_through_processor(&compactor, &terms, &document)
            .await
            .expect("the processor compacts the evolution");
        pretty_assertions::assert_eq!(tickets_json(&processed), literals(), "{name} through the processor");
    }
}
