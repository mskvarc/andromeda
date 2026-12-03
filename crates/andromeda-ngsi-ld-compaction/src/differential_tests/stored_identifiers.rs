//! An identifier or a reference the entity state holds typed is written into
//! the walk's tree as the URI it is wherever it compacts to its own spelling,
//! and the compact Entity read from that tree is the one the processor route
//! reads from the text of the same document. Where compaction spells it
//! otherwise, the tree holds the string, which is parsed as any text is.

use crate::{
    compacted::Compacted,
    differential_tests::{contexts::test_contexts, now, offline_engine, oracle, rendered, state_of},
    entity_compactor::{EntityCompactor, EntityRead},
    term_context::TermContext,
    walk::Walk,
};
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_length::IDENTIFIER_BYTE_LIMIT, uri::Uri};
use andromeda_ngsi_ld_model::{
    attribute::{instance::Attribute, one_or_many::OneOrMany},
    entity::Entity,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use serde_json::{Value, json};

/// The stored document of a Vehicle named `id` whose `owner` Relationship
/// names `id` as its object and as its `datasetId`.
fn stored_vehicle(id: &str) -> Value {
    json!([{
        "@id": id,
        "@type": ["https://example.org/Vehicle"],
        "https://example.org/owner": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": id}],
            "https://uri.etsi.org/ngsi-ld/datasetId": [{"@id": id}]
        }]
    }])
}

/// How many URIs `node` holds typed.
fn typed_uris(node: &Compacted<'_>) -> usize {
    match node {
        Compacted::Uri(_) => 1,
        Compacted::Array(items) => items.iter().map(typed_uris).sum(),
        Compacted::Object(members) => members.iter().map(|(_, member)| typed_uris(member)).sum(),
        Compacted::Null | Compacted::Boolean(_) | Compacted::Number(_) | Compacted::String(_) | Compacted::Geometry(_) | Compacted::TypeName(_) => 0,
    }
}

/// The `id`, the `owner` object and the `owner` `datasetId` of `entity`.
fn identifiers(entity: &Entity) -> (Identifier, Vec<Uri>, Vec<Option<Identifier>>) {
    let owner = entity.attrs.values().flat_map(|value| value.instances());
    let objects = owner
        .clone()
        .filter_map(|instance| match instance {
            Attribute::Relationship(relationship) => Some(relationship.object.clone()),
            Attribute::Property(_)
            | Attribute::GeoProperty(_)
            | Attribute::LanguageProperty(_)
            | Attribute::VocabProperty(_)
            | Attribute::JsonProperty(_)
            | Attribute::ListProperty(_)
            | Attribute::ListRelationship(_) => None,
        })
        .flat_map(OneOrMany::into_vec)
        .collect();
    let dataset_ids = owner.map(|instance| instance.dataset_id().cloned()).collect();
    (entity.id.clone(), objects, dataset_ids)
}

/// Clause 4.6.2: the identifier the store holds is a URI, so an `@id`, a
/// Relationship's object and a `datasetId` written in their stored spelling
/// are that URI. Every form a URI is held in, a URN, a URL with a port and dot
/// segments, an IRI with characters outside ASCII and an identifier at the
/// length bound, reaches the compact Entity as the URI the state holds, and
/// the compact Entity is the one the processor route reads from text. Under a
/// prefix that shortens the identifier to a compact IRI, the string is parsed.
#[tokio::test]
async fn a_stored_identifier_reaches_the_compact_entity_as_the_uri_the_state_holds() {
    let at_the_bound = format!("urn:ngsi-ld:Vehicle:{}", "a".repeat(IDENTIFIER_BYTE_LIMIT - "urn:ngsi-ld:Vehicle:".len()));
    let cases = [
        ("core-only", "urn:ngsi-ld:Vehicle:1", 3),
        ("core-only", "http://Example.COM:8080/a/./b/../c", 3),
        ("core-only", "urn:ngsi-ld:Ciudad:Par\u{ed}s", 3),
        ("core-only", at_the_bound.as_str(), 3),
        ("prefixes", "urn:ngsi-ld:Vehicle:1", 3),
        ("prefixes", "http://example.org/vehicle/v1", 0),
    ];
    let engine = offline_engine();
    let contexts = test_contexts();
    for (name, id, uris) in cases {
        let context = contexts.iter().find(|context| context.name == name).expect("the test context exists");
        let compactor = engine.compactor(&context.spec);
        let stored = stored_vehicle(id);
        let state = state_of(&stored);
        let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"));
        let tree = Compacted::Object(
            Walk::new(&terms)
                .compact_state(&state, SysAttrsInclusion::Strip)
                .expect("the walk decides the entity"),
        );
        let read = EntityRead {
            id_override: None,
            sys_attrs: SysAttrsInclusion::Strip,
            now: now(),
        };
        let walked = EntityCompactor::new(&compactor).entity(&state, &read).await.expect("the entity compacts");
        let expected = oracle::processor_entity(&compactor, &stored, None, SysAttrsInclusion::Strip, now())
            .await
            .expect("the processor route reads the entity");

        pretty_assertions::assert_eq!(typed_uris(&tree), uris, "{id} under {name}");
        pretty_assertions::assert_eq!(identifiers(&walked), identifiers(&expected), "{id} under {name}");
        pretty_assertions::assert_eq!(rendered(Ok(walked)), rendered(Ok(expected)), "{id} under {name}");
    }
}
