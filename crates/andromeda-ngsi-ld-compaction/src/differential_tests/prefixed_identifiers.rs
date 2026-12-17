//! Identifiers a prefix term of the request context begins, compacted by the
//! walk and by the processor route alike: whole where a response or a
//! notification writes them, as compact IRIs where a request forwarded to a
//! Context Source writes them.

use crate::{
    differential_tests::{now, offline_engine, oracle, rendered, state_of},
    entity_compactor::{EntityCompactor, EntityRead},
};
use andromeda_json_literal::JsonLiteral;
use andromeda_jsonld::{context_spec::ContextSpec, engine::context_compactor::ContextCompactor};
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{Value, json};

/// A Vehicle stored with every kind of identifier under
/// `http://example.org/vehicle/`: its `id`, an attribute named under it, a
/// Relationship's `object` and `datasetId`, the entries of a `ListRelationship`,
/// a node reference as a Property value, and a value under a term the request
/// context types `@id`.
fn stored_vehicle() -> Value {
    json!([{
        "@id": "http://example.org/vehicle/v1",
        "@type": ["https://example.org/Vehicle"],
        "http://example.org/vehicle/speed": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 80}]
        }],
        "https://example.org/owner": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Relationship"],
            "https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "http://example.org/vehicle/p1"}],
            "https://uri.etsi.org/ngsi-ld/datasetId": [{"@id": "http://example.org/vehicle/d1"}]
        }],
        "https://example.org/route": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/ListRelationship"],
            "https://uri.etsi.org/ngsi-ld/hasObjectList": [{"@list": [
                {"https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "http://example.org/vehicle/s1"}]},
                {"https://uri.etsi.org/ngsi-ld/hasObject": [{"@id": "http://example.org/vehicle/s2"}]}
            ]}]
        }],
        "https://example.org/ref": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@id": "http://example.org/vehicle/n1"}]
        }],
        "https://example.org/data": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"https://example.org/link": [{"@id": "http://example.org/vehicle/n2"}]}]
        }]
    }])
}

/// The request context: the prefix `ex` for every identifier of the stored
/// Vehicle, and `link` typed `@id`.
fn prefixed_context() -> ContextSpec {
    let context = json!({"ex": "http://example.org/vehicle/", "link": {"@id": "https://example.org/link", "@type": "@id"}});
    ContextSpec::from_body(JsonLiteral::admit(&context.to_string()).expect("an admissible context"))
}

/// The stored Vehicle compacted with `compactor` by the walk, held to what
/// the processor route reads from the same document, as JSON.
async fn compacted_by_both_routes(compactor: &ContextCompactor<'_>) -> Value {
    let stored = stored_vehicle();
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let walked = EntityCompactor::new(compactor)
        .entity(&state_of(&stored), &read)
        .await
        .expect("the walk compacts the entity");
    let processed = oracle::processor_entity(compactor, &stored, None, SysAttrsInclusion::Strip, now())
        .await
        .expect("the processor route reads the entity");
    let walked = rendered(Ok(walked));
    pretty_assertions::assert_eq!(walked, rendered(Ok(processed)));
    sonic_rs::from_str(&walked.expect("the entity renders")).expect("the rendered entity is JSON")
}

/// Every identifier member of the compacted Vehicle, in the order
/// [`stored_vehicle`] writes them.
fn identifier_members(entity: &Value) -> [&Value; 7] {
    [
        &entity["id"],
        &entity["https://example.org/owner"]["object"],
        &entity["https://example.org/owner"]["datasetId"],
        &entity["https://example.org/route"]["objectList"][0]["object"],
        &entity["https://example.org/route"]["objectList"][1]["object"],
        &entity["https://example.org/ref"]["value"]["id"],
        &entity["https://example.org/data"]["value"]["link"],
    ]
}

/// Tables 5.2.4-1, 5.2.6-1 and 5.2.37-1 type the Entity `id`, a Relationship's
/// `object` and `datasetId` and each `objectList` entry "Valid URI", and
/// clause 4.6.4 keeps the content of a Property value as written, so under a
/// prefix term that begins each of them a response carries the stored URIs.
/// The attribute name the same prefix begins is a name, compacted to
/// `ex:speed` (clause 5.5.7).
#[tokio::test]
async fn a_response_writes_every_identifier_a_prefix_begins_whole_and_the_name_it_begins_compact() {
    let engine = offline_engine();
    let spec = prefixed_context();

    let entity = compacted_by_both_routes(&engine.compactor(&spec)).await;

    pretty_assertions::assert_eq!(
        identifier_members(&entity),
        [
            &json!("http://example.org/vehicle/v1"),
            &json!("http://example.org/vehicle/p1"),
            &json!("http://example.org/vehicle/d1"),
            &json!("http://example.org/vehicle/s1"),
            &json!("http://example.org/vehicle/s2"),
            &json!("http://example.org/vehicle/n1"),
            &json!("http://example.org/vehicle/n2"),
        ],
        "{entity}"
    );
    pretty_assertions::assert_eq!(entity["ex:speed"]["value"], json!(80), "{entity}");
}

/// Clause 4.3.6.6 compacts the payload of a forwarded request "as defined by
/// the JSON-LD specification", whose IRI compaction makes a compact IRI of an
/// identifier a prefix term begins, and the Context Source expands it back.
#[tokio::test]
async fn a_forwarded_request_writes_every_identifier_a_prefix_begins_as_a_compact_iri() {
    let engine = offline_engine();
    let spec = prefixed_context();

    let entity = compacted_by_both_routes(&engine.forwarding_compactor(&spec)).await;

    pretty_assertions::assert_eq!(
        identifier_members(&entity),
        [
            &json!("ex:v1"),
            &json!("ex:p1"),
            &json!("ex:d1"),
            &json!("ex:s1"),
            &json!("ex:s2"),
            &json!("ex:n1"),
            &json!("ex:n2"),
        ],
        "{entity}"
    );
    pretty_assertions::assert_eq!(entity["ex:speed"]["value"], json!(80), "{entity}");
}
