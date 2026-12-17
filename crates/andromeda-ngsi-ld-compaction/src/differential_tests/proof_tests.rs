//! An `ngsildproof` sub-attribute compacted by the walk, through the
//! property-scoped context of its term, the type-scoped context of its
//! proof's type and the property-scoped context of `proofPurpose` (clause
//! 4.5.2.2), held to the processor under every test context.

use crate::{
    differential_tests::{
        contexts::test_contexts,
        corpus::{core, stamped},
        now,
        offline_engine,
        oracle,
        rendered,
        state_of,
    },
    entity_compactor::{EntityCompactor, EntityRead},
    state_reading::{WalkError, walk_entity},
    term_context::TermContext,
    undecidable::Undecidable,
};
use andromeda_jsonld::{context_spec::ContextSpec, engine::options::IdentifierCompaction};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{Value, json};

/// A Vehicle whose `speed` carries a Data Integrity proof of it, sealed to
/// the Vehicle's identifier and type.
fn proved_vehicle() -> Value {
    json!({
        "id": "urn:ngsi-ld:Vehicle:proved",
        "type": "Vehicle",
        "speed": {
            "type": "Property",
            "value": 80,
            "ngsildproof": {
                "type": "Property",
                "value": {
                    "type": "DataIntegrityProof",
                    "cryptosuite": "eddsa-rdfc-2022",
                    "created": "2026-01-01T00:00:00Z",
                    "verificationMethod": "did:example:issuer#key-1",
                    "proofPurpose": "assertionMethod",
                    "proofValue": "z58DAdFfa9SkqZMVPxAQpic7ndSayn1PzZs6ZjWp1CktyGesjuTSwRdoWhAfGFCF5bppETSTojQCrfFPP2oumHKtz"
                },
                "entityIdSealed": "urn:ngsi-ld:Vehicle:proved",
                "entityTypeSealed": "Vehicle",
                "observedAt": "2026-01-01T00:00:00Z"
            }
        }
    })
}

#[tokio::test]
async fn an_ngsildproof_attribute_compacts_as_the_processor_compacts_it_under_every_context() {
    let engine = offline_engine();
    let stored = stamped(&engine, vec![core("proved", proved_vehicle())]).await;
    let [document] = stored.as_slice() else {
        panic!("one stored document");
    };
    let state = state_of(&document.expanded);
    for context in test_contexts() {
        let compactor = engine.compactor(&context.spec);
        let typed = EntityCompactor::new(&compactor);
        for sys_attrs in [SysAttrsInclusion::Include, SysAttrsInclusion::Strip] {
            let read = EntityRead {
                id_override: None,
                sys_attrs,
                now: now(),
            };
            let expected = rendered(oracle::processor_entity(&compactor, &document.expanded, None, sys_attrs, now()).await);
            let actual = rendered(typed.entity(&state, &read).await.map_err(|error| error.to_string()));
            pretty_assertions::assert_eq!(actual, expected, "under {} with {sys_attrs:?}", context.name);
        }
    }
}

#[tokio::test]
async fn the_walk_decides_an_ngsildproof_attribute_once_its_scoped_contexts_are_processed() {
    let engine = offline_engine();
    let stored = stamped(&engine, vec![core("proved", proved_vehicle())]).await;
    let [document] = stored.as_slice() else {
        panic!("one stored document");
    };
    let state = state_of(&document.expanded);
    let core_only = ContextSpec::core_only();
    let compactor = engine.compactor(&core_only);
    let terms = TermContext::new(
        compactor.processed_context().await.expect("the core context processes"),
        IdentifierCompaction::Whole,
    );
    let mut asked = 0_usize;
    let mut walked = walk_entity(&terms, &state, None, SysAttrsInclusion::Strip);
    while matches!(walked, Err(WalkError::Undecidable(Undecidable::UnpreparedScope))) && asked < 4 {
        asked += 1;
        terms.prepare_wanted(&compactor).await.expect("the scoped contexts process");
        walked = walk_entity(&terms, &state, None, SysAttrsInclusion::Strip);
    }
    let entity = walked.unwrap_or_else(|error| panic!("the walk decides the entity: {error:?}"));
    let rendered: Value = sonic_rs::to_string(&entity)
        .and_then(|text| sonic_rs::from_str(&text))
        .expect("the compact entity renders");
    let proof = &rendered["speed"]["ngsildproof"];
    pretty_assertions::assert_eq!(
        proof["value"],
        json!({
            "created": "2026-01-01T00:00:00Z",
            "cryptosuite": "eddsa-rdfc-2022",
            "proofPurpose": "assertionMethod",
            "proofValue": "z58DAdFfa9SkqZMVPxAQpic7ndSayn1PzZs6ZjWp1CktyGesjuTSwRdoWhAfGFCF5bppETSTojQCrfFPP2oumHKtz",
            "type": "DataIntegrityProof",
            "verificationMethod": "did:example:issuer#key-1"
        })
    );
    pretty_assertions::assert_eq!(proof["entityIdSealed"], json!("urn:ngsi-ld:Vehicle:proved"));
    pretty_assertions::assert_eq!(proof["entityTypeSealed"], json!("Vehicle"));
    pretty_assertions::assert_eq!(asked, 3, "the proof's term, its type and its purpose each ask for one context");
    let again = walk_entity(&terms, &state, None, SysAttrsInclusion::Strip);
    assert!(again.is_ok(), "a second entity walks through the processed contexts at once: {again:?}");
}
