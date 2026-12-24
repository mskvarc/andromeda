//! A store read under a context whose terms alias core terms or reshape what
//! is compacted under them reads the stored entity typed, and the typed
//! entity is written with the core terms alone (clauses 4.4 and 4.5.0).

use crate::{
    differential_tests::{contexts::test_contexts, corpus, now, offline_engine, state_of},
    entity_compactor::{EntityCompactor, EntityRead},
};
use andromeda_jsonld::engine::processor::JsonLdEngine;
use andromeda_ngsi_ld_entity::entity_state::EntityState;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_representation::sys_attrs::SysAttrsInclusion;
use sonic_rs::{JsonValueTrait, Value, json};

/// A stored Vehicle whose `speed` is a Property of 50.
fn stored_vehicle() -> EntityState {
    state_of(&json!([{
        "@id": "urn:ngsi-ld:Vehicle:1",
        "@type": ["https://uri.etsi.org/ngsi-ld/default-context/Vehicle"],
        "https://uri.etsi.org/ngsi-ld/default-context/speed": [{
            "@type": ["https://uri.etsi.org/ngsi-ld/Property"],
            "https://uri.etsi.org/ngsi-ld/hasValue": [{"@value": 50}]
        }]
    }]))
}

/// The entity `entity`, written under the core context, as the store holds
/// it.
async fn stored(engine: &JsonLdEngine, entity: Value) -> EntityState {
    let documents = corpus::stamped(engine, vec![corpus::core("aliased", entity)]).await;
    let document = documents.first().expect("one stored document");
    state_of(&document.expanded)
}

/// `state` read under the test context `name`, rendered.
async fn read_under(engine: &JsonLdEngine, name: &str, state: &EntityState) -> Value {
    let context = test_contexts()
        .into_iter()
        .find(|context| context.name == name)
        .expect("the test context exists");
    let compactor = engine.compactor(&context.spec);
    let read = EntityRead {
        id_override: None,
        sys_attrs: SysAttrsInclusion::Strip,
        now: now(),
    };
    let entity = EntityCompactor::new(&compactor)
        .entity(state, &read)
        .await
        .unwrap_or_else(|error| panic!("the entity reads typed under {name}: {error}"));
    sonic_rs::to_string(&entity)
        .and_then(|text| sonic_rs::from_str::<Value>(&text))
        .expect("the compact entity renders")
}

/// Clauses 4.4 and 4.5.0: a context aliasing `@type` or `ngsi-ld:hasValue`
/// makes compaction select the alias, the entity still reads typed, and the
/// typed entity is written with the core terms alone.
#[tokio::test]
async fn a_store_read_under_an_aliasing_context_reads_typed() {
    let engine = offline_engine();
    for name in ["value-hijack", "set-container"] {
        let rendered = read_under(&engine, name, &stored_vehicle()).await;
        pretty_assertions::assert_eq!(rendered["id"], json!("urn:ngsi-ld:Vehicle:1"), "{name}: {rendered}");
        pretty_assertions::assert_eq!(rendered["type"], json!("Vehicle"), "{name}: {rendered}");
        pretty_assertions::assert_eq!(rendered["speed"], json!({"type": "Property", "value": 50}), "{name}: {rendered}");
        assert!(rendered.get("tps").is_none() && rendered["speed"].get("v").is_none(), "{name}: {rendered}");
    }
}

/// A context the walk leaves to the processor (an `@index` container on an
/// attribute term) still reads the entity typed.
#[tokio::test]
async fn a_store_read_through_the_processor_reads_typed() {
    let rendered = read_under(&offline_engine(), "index-container", &stored_vehicle()).await;
    pretty_assertions::assert_eq!(rendered["type"], json!("Vehicle"), "{rendered}");
    pretty_assertions::assert_eq!(rendered["speed"]["value"], json!(50), "{rendered}");
}

/// Clauses 4.7.1 and 4.4: a `GeoProperty` value is a `GeoJSON` geometry, whose
/// `type` compaction writes under the context's alias of `@type` (as an array
/// under a `@set` alias), and whose type token and `coordinates` it writes
/// under the context's own terms for the Core context's `GeoJSON` terms. The
/// geometry reads typed through those terms, by the walk and by the processor
/// alike, and is written with the core terms.
#[tokio::test]
async fn a_geometry_reads_typed_under_a_context_aliasing_type() {
    let engine = offline_engine();
    let state = stored(
        &engine,
        json!({
            "id": "urn:ngsi-ld:Vehicle:geo",
            "type": "Vehicle",
            "speed": {"type": "Property", "value": 50},
            "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "observedAt": "2024-01-01T00:00:00Z"},
            "area": {"type": "GeoProperty", "value": {"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]], "bbox": [0, 0, 1, 1]}}
        }),
    )
    .await;
    for name in ["type-alias", "set-container", "type-alias-indexed", "point-hijack", "coordinates-hijack"] {
        let rendered = read_under(&engine, name, &state).await;
        pretty_assertions::assert_eq!(
            rendered["location"],
            json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}, "observedAt": "2024-01-01T00:00:00Z"}),
            "{name}: {rendered}"
        );
        pretty_assertions::assert_eq!(
            rendered["area"]["value"],
            json!({"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]], "bbox": [0, 0, 1, 1]}),
            "{name}: {rendered}"
        );
    }
}

/// Clause 4.5.22.2: every entry of an `objectList` holds its target under
/// `object`, which compaction writes under the term the context defines for
/// `ngsi-ld:hasObject` (as an array under a `@set` term). The entries read
/// through that term, as the object of a Relationship does, and are written
/// with `object`.
#[tokio::test]
async fn a_list_relationship_reads_typed_under_a_context_aliasing_has_object() {
    let engine = offline_engine();
    let state = stored(
        &engine,
        json!({
            "id": "urn:ngsi-ld:Vehicle:list",
            "type": "Vehicle",
            "owner": {"type": "Relationship", "object": "urn:ngsi-ld:Person:1"},
            "passengers": {"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Person:1"}, {"object": "urn:ngsi-ld:Person:2"}]}
        }),
    )
    .await;
    for name in ["object-alias", "set-container"] {
        let rendered = read_under(&engine, name, &state).await;
        pretty_assertions::assert_eq!(
            rendered["owner"],
            json!({"type": "Relationship", "object": "urn:ngsi-ld:Person:1"}),
            "{name}: {rendered}"
        );
        pretty_assertions::assert_eq!(
            rendered["passengers"],
            json!({"type": "ListRelationship", "objectList": [{"object": "urn:ngsi-ld:Person:1"}, {"object": "urn:ngsi-ld:Person:2"}]}),
            "{name}: {rendered}"
        );
    }
}

/// JSON-LD 1.1 section 4.6: compaction writes a geometry's foreign member
/// under an attribute term with a `@set` container as an array. The member is
/// data of the geometry (IETF RFC 7946 section 6.1), so the store read keeps
/// it as compaction wrote it.
#[tokio::test]
async fn a_geometry_foreign_member_under_an_attribute_set_term_reads_as_compacted() {
    let engine = offline_engine();
    let state = stored(
        &engine,
        json!({
            "id": "urn:ngsi-ld:Vehicle:tags",
            "type": "Vehicle",
            "area": {"type": "GeoProperty", "value": {"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]], "tags": ["a"]}}
        }),
    )
    .await;
    let rendered = read_under(&engine, "attribute-set-container", &state).await;
    pretty_assertions::assert_eq!(
        rendered["area"],
        json!({"type": "GeoProperty", "value": {"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]], "tags": ["a"]}}),
        "{rendered}"
    );
}

/// Clause 4.4: a geometry's `id` is its node's `@id`, written back as `id`
/// whether the walk compacts the entity or the processor does (a context the
/// walk leaves to the processor).
#[tokio::test]
async fn a_geometry_identifier_reads_back_as_id_through_the_walk_and_the_processor() {
    let engine = offline_engine();
    let state = stored(
        &engine,
        json!({
            "id": "urn:ngsi-ld:Vehicle:geometry-id",
            "type": "Vehicle",
            "speed": {"type": "Property", "value": 50},
            "location": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.5, 2.5], "id": "urn:ngsi-ld:Geometry:1"}},
            "area": {"type": "GeoProperty", "value": {"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]], "id": "area 1", "bbox": [0, 0, 1, 1]}}
        }),
    )
    .await;
    for name in ["none", "type-alias", "index-container"] {
        let rendered = read_under(&engine, name, &state).await;
        pretty_assertions::assert_eq!(
            rendered["location"]["value"],
            json!({"type": "Point", "coordinates": [1.5, 2.5], "id": "urn:ngsi-ld:Geometry:1"}),
            "{name}: {rendered}"
        );
        pretty_assertions::assert_eq!(
            rendered["area"]["value"],
            json!({"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]], "id": "area 1", "bbox": [0, 0, 1, 1]}),
            "{name}: {rendered}"
        );
    }
}

/// Clause 4.15: `lang` tells the language an answer picked, so an instance the
/// store holds with a sub-attribute of that name is read without it, and the
/// answer writes no second `lang` beside its own. An attribute the store holds
/// under the name is read as any other, whether the walk compacts the entity or
/// the processor does (a context the walk leaves to the processor).
#[tokio::test]
async fn a_stored_sub_attribute_named_lang_is_not_read_and_a_stored_attribute_is() {
    const LANG: &str = "https://uri.etsi.org/ngsi-ld/lang";
    let engine = offline_engine();
    let mut state = stored_vehicle();
    let speed = "https://uri.etsi.org/ngsi-ld/default-context/speed";
    let attribute = state.attributes().get(speed).expect("the attribute").clone();
    let lang: AttributeName = LANG.parse().expect("an attribute name");
    state
        .attributes_mut()
        .get_mut(speed)
        .and_then(|instances| instances.get_mut(None))
        .expect("the default instance")
        .sub_attributes_mut()
        .insert(lang.clone(), attribute.clone());
    state.attributes_mut().insert(lang, attribute);
    for name in ["none", "index-container"] {
        let rendered = read_under(&engine, name, &state).await;
        let speed = json!({"type": "Property", "value": 50});
        pretty_assertions::assert_eq!(rendered["speed"], speed, "{name}: {rendered}");
        pretty_assertions::assert_eq!(rendered["lang"], speed, "{name}: {rendered}");
    }
}
