//! An identifier or a reference the entity state holds typed is written into
//! the walk's tree as the URI it is wherever it compacts to its own spelling,
//! and the compact Entity read from that tree is the one the processor route
//! reads from the text of the same document. Where compaction spells it
//! otherwise, the tree holds the string, which is parsed as any text is.

use crate::{
    compacted::Compacted,
    differential_tests::{contexts::test_contexts, documents::written_documents, now, offline_engine, oracle, rendered, state_of},
    entity_compactor::{EntityCompactor, EntityRead},
    processor_fallback::temporal_through_processor,
    term_context::TermContext,
    walk::Walk,
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::options::IdentifierCompaction};
use andromeda_ngsi_ld_entity::document::EntityDocument;
use andromeda_ngsi_ld_lexicon::{identifier::Identifier, identifier_length::IDENTIFIER_BYTE_LIMIT, uri::Uri};
use andromeda_ngsi_ld_model::{
    attribute::{instance::Attribute, one_or_many::OneOrMany},
    entity::Entity,
    entity_system_times::EntitySystemTimes,
    temporal::temporal_document::TemporalDocument,
};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use indexmap::IndexMap;
use sonic_rs::{Value, json};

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
            Attribute::Relationship(relationship) => relationship.object.read().cloned(),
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
/// the compact Entity is the one the processor route reads from text. A
/// prefix term that begins the identifier leaves it whole, as a response
/// writes it (Tables 5.2.4-1 and 5.2.6-1).
#[tokio::test]
async fn a_stored_identifier_reaches_the_compact_entity_as_the_uri_the_state_holds() {
    let at_the_bound = format!("urn:ngsi-ld:Vehicle:{}", "a".repeat(IDENTIFIER_BYTE_LIMIT - "urn:ngsi-ld:Vehicle:".len()));
    let cases = [
        ("core-only", "urn:ngsi-ld:Vehicle:1", 3),
        ("core-only", "http://Example.COM:8080/a/./b/../c", 3),
        ("core-only", "urn:ngsi-ld:Ciudad:Par\u{ed}s", 3),
        ("core-only", at_the_bound.as_str(), 3),
        ("prefixes", "urn:ngsi-ld:Vehicle:1", 3),
        ("prefixes", "http://example.org/vehicle/v1", 3),
        ("base", "http://example.org/entities/e1", 3),
        ("base", "urn:ngsi-ld:Vehicle:1", 3),
    ];
    let engine = offline_engine();
    let contexts = test_contexts();
    for (name, id, uris) in cases {
        let context = contexts.iter().find(|context| context.name == name).expect("the test context exists");
        let compactor = engine.compactor(&context.spec);
        let stored = stored_vehicle(id);
        let state = state_of(&stored);
        let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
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

/// The base every request context below sets, under which every identifier
/// of the stored documents lies.
const BASE: &str = "http://example.org/entities/";

/// A request context written in the body as `context`.
fn body_context(context: &Value) -> ContextSpec {
    ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"))
}

/// Request contexts that set a `@base` in every value it takes, each beside a
/// term of its own, so the definition stays a context of its own.
fn based_contexts() -> [ContextSpec; 4] {
    [
        body_context(&json!({"@base": BASE, "ref": "https://example.org/ref"})),
        body_context(&json!([{"@base": BASE}, {"ref": "https://example.org/ref"}])),
        body_context(&json!({"@base": "entities/", "ref": "https://example.org/ref"})),
        body_context(&json!({"@base": null, "ref": "https://example.org/ref"})),
    ]
}

/// Clauses 4.6.4, 5.2.4 and 5.2.6: an NGSI-LD document has no base IRI, so
/// under a request context that sets a `@base`, whatever its value, the
/// Entity's `id`, a Relationship's `object`, its `datasetId` and a node
/// reference inside a Property value are compacted to the URIs the state
/// holds, by the walk as by the processor route.
#[tokio::test]
async fn a_request_base_leaves_every_stored_identifier_and_node_reference_as_stored() {
    let id = format!("{BASE}e1");
    let target = format!("{BASE}n1");
    let mut stored = stored_vehicle(&id);
    stored[0]["https://example.org/ref"] = json!([{
        "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
        "https://uri.etsi.org/ngsi-ld/hasValue": [{"@id": target}]
    }]);
    let state = state_of(&stored);
    let engine = offline_engine();
    for spec in based_contexts() {
        let compactor = engine.compactor(&spec);
        let read = EntityRead {
            id_override: None,
            sys_attrs: SysAttrsInclusion::Strip,
            now: now(),
        };
        let walked = EntityCompactor::new(&compactor).entity(&state, &read).await.expect("the entity compacts");
        let expected = oracle::processor_entity(&compactor, &stored, None, SysAttrsInclusion::Strip, now())
            .await
            .expect("the processor route reads the entity");
        let uri: Uri = id.parse().expect("a URI");
        let written = sonic_rs::to_string(&walked)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the entity renders");

        let identifier = Identifier::try_from(uri.clone()).expect("an identifier");
        pretty_assertions::assert_eq!(identifiers(&walked), (identifier.clone(), vec![uri], vec![Some(identifier), None]), "{spec:?}");
        pretty_assertions::assert_eq!(written["ref"]["value"], json!({"id": target}), "{spec:?}");
        pretty_assertions::assert_eq!(rendered(Ok(walked)), rendered(Ok(expected)), "{spec:?}");
    }
}

/// Table 5.2.6-2: an `instanceId` is a valid URI, so under a request context
/// whose `@base` every identifier of a Temporal Evolution lies under, each is
/// compacted to the URI the document holds, by the walk as by the processor
/// route.
#[tokio::test]
async fn a_request_base_leaves_every_instance_id_of_a_temporal_evolution_as_stored() {
    let (_, expanded) = written_documents()
        .into_iter()
        .find(|(name, _)| *name == "temporal-evolution")
        .expect("the corpus holds a Temporal Evolution");
    let document = EntityDocument::from_slice(&sonic_rs::to_vec(&expanded).expect("the document renders")).expect("the canonical codec reads the document");
    let engine = offline_engine();
    let spec = body_context(&json!({"@base": "urn:ngsi-ld:", "ref": "https://example.org/ref"}));
    let compactor = engine.compactor(&spec);
    let terms = TermContext::new(compactor.processed_context().await.expect("the context processes"), IdentifierCompaction::Whole);
    let evolution = TemporalDocument::new(document.clone(), EntitySystemTimes::default(), IndexMap::new());

    let walked = EntityCompactor::new(&compactor)
        .temporal(evolution, SysAttrsInclusion::Include)
        .await
        .expect("the walk reads the Temporal Evolution");
    let expected = temporal_through_processor(&compactor, &terms, &document)
        .await
        .expect("the processor route reads the Temporal Evolution");
    pretty_assertions::assert_eq!(format!("{walked:?}"), format!("{expected:?}"));
    let (entity, _) = walked.into_entity().expect("the Temporal Evolution reads as an entity");
    let written = sonic_rs::to_string(&entity)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the entity renders");

    pretty_assertions::assert_eq!(
        [
            &written["id"],
            &written["speed"][0]["instanceId"],
            &written["speed"][0]["datasetId"],
            &written["speed"][1]["instanceId"],
            &written["speed"][1]["datasetId"],
            &written["isParked"][0]["object"],
        ],
        [
            &json!("urn:ngsi-ld:Vehicle:temporal"),
            &json!("urn:ngsi-ld:attribute:instance:1"),
            &json!("urn:ngsi-ld:Dataset:d"),
            &json!("urn:ngsi-ld:attribute:instance:2"),
            &json!("urn:ngsi-ld:Dataset:d"),
            &json!("urn:ngsi-ld:Parking:1"),
        ],
        "{written}"
    );
}
