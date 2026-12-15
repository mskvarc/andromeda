//! The allocations of reading one stored Entity back into the typed model for
//! a response: the compaction of the stored state with its system times
//! (clause 4.8, `sysAttrs` asked for) by an Entity compactor whose earlier read
//! already holds every name of the Entity.
//!
//! The stored Entity holds N and 2N Properties, each with `unitCode`,
//! `observedAt`, `datasetId`, `createdAt` and `modifiedAt`, read back under the
//! Core @context and under a user @context that gives a term an `@set`
//! container, so the cost per Attribute is pinned along with the fixed cost.
//! An Entity whose one `JsonProperty` holds a literal of N and 2N members is
//! read back as well, the literal's JSON read from its text into the
//! compacted tree, so the cost per member is pinned.
//!
//! Each count is that of the second read by one compactor. The first read
//! processes the context and fills the compactor's per-operation caches of
//! what each name compacts to, and it is not pinned: those caches are maps
//! whose hashes are seeded per map and whose shard count follows the CPU count
//! of the host, so what filling them allocates differs from run to run and
//! from host to host. A compactor that reads a single Entity pays that fill on
//! top of the pinned count.
//!
//! Each typed member is decoded straight from the compacted tree and each
//! value is admitted by writing its canonical text once, so the counts hold
//! no JSON text written for a member to be read back. The `id` and each
//! `datasetId` reach the typed Entity as the URI the state holds, so the
//! counts hold no parse of their text. The Entity's `type` and its Attribute
//! names reach the typed Entity as the names the walk checked when it
//! compacted them, so the counts hold no decoding of their text; a name short
//! enough to be held inline is cloned without an allocation. A value and an
//! identifier that compact to themselves are written by the walk, so the
//! counts hold no answer of the processor for them. The Entity's object and
//! each instance's object are created for their members, so each is one
//! allocation; the Entity's object, holding more than a few members, takes one
//! more for the index of its names. An Attribute of one instance and a member
//! of one value are handed to the walk without a vector of their own.
//!
//! The measurement counts the allocations of the calling thread alone, so the
//! other tests of the binary do not disturb it; the compaction runs on a
//! current-thread runtime for that reason. A change that moves a count updates
//! its pinned figure in the same change.

#![expect(
    clippy::expect_used,
    reason = "clippy reaches only `#[test]` functions in a member crate's integration test, and these helpers fail the test by panicking"
)]
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::processor::JsonLdEngine};
use andromeda_ngsi_ld_compaction::entity_compactor::{EntityCompactor, EntityRead};
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_model::request_body_fixture::USER_CONTEXT;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use chrono::{TimeZone, Utc};
use std::fmt::{Error as FormatError, Write};
use tokio::runtime::{Builder, Runtime};

/// The Attributes of the smaller stored Entity.
const ATTRIBUTES: usize = 50;

/// Allocations reading back the stored Entity of 50 and of 100 Attributes
/// under the Core @context.
const CORE_READ_BACK_ALLOCATIONS: [u64; 2] = [766, 1_518];

/// Allocations reading back the stored Entity of 50 and of 100 Attributes
/// under the user @context that gives `a0` a container.
const USER_CONTEXT_READ_BACK_ALLOCATIONS: [u64; 2] = [767, 1_519];

/// The stored document of an Entity holding `attributes` Properties
/// `https://example.org/a0`, `https://example.org/a1`, and so on, each with
/// `unitCode`, `observedAt`, `datasetId` and the system times the broker
/// stamps.
fn stored_document(attributes: usize) -> Result<String, FormatError> {
    let mut text = String::with_capacity(attributes * 640 + 128);
    text.push_str(r#"[{"@id":"urn:ngsi-ld:Vehicle:1","@type":["https://example.org/Vehicle"]"#);
    for attribute in 0..attributes {
        write!(
            text,
            concat!(
                r#","https://example.org/a{attribute}":[{{"@type":["https://uri.etsi.org/ngsi-ld/Property"],"#,
                r#""https://uri.etsi.org/ngsi-ld/hasValue":[{{"@value":{attribute}.5}}],"#,
                r#""https://uri.etsi.org/ngsi-ld/unitCode":[{{"@value":"CEL"}}],"#,
                r#""https://uri.etsi.org/ngsi-ld/observedAt":[{{"@type":"https://uri.etsi.org/ngsi-ld/DateTime","@value":"2026-01-01T00:00:00Z"}}],"#,
                r#""https://uri.etsi.org/ngsi-ld/datasetId":[{{"@id":"urn:ngsi-ld:Dataset:{attribute}"}}],"#,
                r#""https://uri.etsi.org/ngsi-ld/createdAt":[{{"@type":"https://uri.etsi.org/ngsi-ld/DateTime","@value":"2026-10-01T17:39:35.497983Z"}}],"#,
                r#""https://uri.etsi.org/ngsi-ld/modifiedAt":[{{"@type":"https://uri.etsi.org/ngsi-ld/DateTime","@value":"2026-10-01T17:40:00Z"}}]}}]"#
            ),
            attribute = attribute,
        )?;
    }
    text.push_str("}]");
    Ok(text)
}

/// The members of the smaller stored JSON literal.
const JSON_MEMBERS: usize = 100;

/// Allocations reading back the stored Entity whose one `JsonProperty` holds
/// a literal of 100 and of 200 members, under the Core @context.
const JSON_PROPERTY_READ_BACK_ALLOCATIONS: [u64; 2] = [746, 1_450];

/// The stored document of an Entity whose one `JsonProperty` holds an object
/// of `members` members, each an object of a number, a string and an array.
fn stored_json_property(members: usize) -> Result<String, FormatError> {
    let mut text = String::with_capacity(members * 64 + 256);
    text.push_str(concat!(
        r#"[{"@id":"urn:ngsi-ld:Thing:1","@type":["https://example.org/Thing"],"https://example.org/tickets":[{"#,
        r#""@type":["https://uri.etsi.org/ngsi-ld/JsonProperty"],"https://uri.etsi.org/ngsi-ld/hasJSON":[{"@type":"@json","@value":{"#
    ));
    for member in 0..members {
        if member > 0 {
            text.push(',');
        }
        write!(text, r#""m{member}":{{"n":{member}.5,"s":"text {member}","l":[{member},true,null]}}"#)?;
    }
    text.push_str("}}]}]}]");
    Ok(text)
}

/// The allocations of reading the stored document `document`, an Entity of
/// `attributes` Attributes, back under `context` a second time by one
/// compactor.
fn counted_read_back(runtime: &Runtime, engine: &JsonLdEngine, context: &ContextSpec, document: &str, attributes: usize) -> u64 {
    let state = EntityState::from_slice(document.as_bytes()).expect("the stored Entity decodes");
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Include,
        now: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).single().expect("an instant"),
    };
    let compactor = engine.compactor(context);
    let entities = EntityCompactor::new(&compactor);
    let read_back = || runtime.block_on(entities.entity(&state, &read)).expect("the Entity compacts");
    drop(read_back());
    let mut entity = None;
    let measured = allocation_counter::measure(|| entity = Some(read_back()));
    let entity = entity.expect("the read ran");
    assert_eq!(entity.attrs.len(), attributes);
    measured.count_total
}

/// The allocations of reading back the stored Entities of `ATTRIBUTES` and
/// twice as many Attributes under `context`.
fn read_back_counts(context: &ContextSpec) -> [u64; 2] {
    let runtime = Builder::new_current_thread().enable_all().build().expect("the runtime builds");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    [ATTRIBUTES, 2 * ATTRIBUTES].map(|attributes| {
        let document = stored_document(attributes).expect("the document is written");
        counted_read_back(&runtime, &engine, context, &document, attributes)
    })
}

#[test]
fn reading_back_a_stored_entity_under_the_core_context_makes_the_pinned_allocations() {
    assert_eq!(read_back_counts(&ContextSpec::core_only()), CORE_READ_BACK_ALLOCATIONS);
}

#[test]
fn reading_back_a_stored_entity_under_a_user_context_with_a_container_makes_the_pinned_allocations() {
    let context = ContextSpec::from_body(JsonLiteral::admit(USER_CONTEXT).expect("an admissible context"));
    assert_eq!(read_back_counts(&context), USER_CONTEXT_READ_BACK_ALLOCATIONS);
}

#[test]
fn reading_back_a_stored_json_property_makes_the_pinned_allocations() {
    let runtime = Builder::new_current_thread().enable_all().build().expect("the runtime builds");
    let engine = JsonLdEngine::builder().allow_remote(false).build().expect("the engine builds");
    let counts = [JSON_MEMBERS, 2 * JSON_MEMBERS].map(|members| {
        let document = stored_json_property(members).expect("the document is written");
        counted_read_back(&runtime, &engine, &ContextSpec::core_only(), &document, 1)
    });
    assert_eq!(counts, JSON_PROPERTY_READ_BACK_ALLOCATIONS);
}
