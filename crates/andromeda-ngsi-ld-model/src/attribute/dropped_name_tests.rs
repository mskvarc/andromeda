//! ETSI GS CIM 009 clause 5.5.7 and the JSON-LD 1.1 API Expansion Algorithm
//! step 13.3: a member whose name the context maps to null is dropped with
//! everything it holds, so the decode leaves it unread wherever an attribute
//! name stands.

use crate::{
    attribute::{
        instance::{Attribute, AttributeValue},
        merge_member::MergeMember,
    },
    entity::{Entity, EntityPatch},
    request_body::RequestBody,
    temporal::{temporal_entity::TemporalEntity, written_temporal_entity::WrittenTemporalEntity},
};
use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_lexicon::attribute_name::AttributeName;
use andromeda_ngsi_ld_representation::{
    container_terms::ContainerTerms,
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::{ExpansionKeyTerms, TermReading},
};
use sonic_rs::{Value, json};

/// The terms of a context mapping `dropped` to null by a `null` definition and
/// `nulled` by a `null` `@id`.
fn null_mapping_terms() -> ContextTerms {
    let mut keys = ExpansionKeyTerms::core().clone();
    keys.record("dropped", TermReading::NullMapped);
    keys.record("nulled", TermReading::NullMapped);
    ContextTerms::new(CoreTermAliases::keyword_spellings().clone(), ContainerTerms::none(), keys)
}

/// The names of the attributes `entity` holds, in order.
fn attribute_names<M>(entity: &Entity<M>) -> Vec<&str> {
    entity.attrs.keys().map(AttributeName::as_str).collect()
}

/// The one instance the attribute `name` of `entity` holds.
fn only_instance<'e>(entity: &'e Entity, name: &str) -> &'e Attribute {
    match entity.attrs.get(name) {
        Some(AttributeValue::Single(instance)) => instance,
        other => panic!("one instance of {name}: {other:?}"),
    }
}

/// `body` read as an Entity under the null-mapping terms.
fn entity(body: &Value) -> Entity {
    <Entity>::from_request_text(body.to_string().as_bytes(), null_mapping_terms().reading()).expect("the entity reads")
}

/// The member is left unread, so nothing it holds is refused, `{"type":
/// "Bogus"}`, which is no attribute, included.
#[test]
fn an_attribute_the_context_maps_to_null_is_left_unread_whatever_it_holds() {
    let read = entity(&json!({
        "id": "urn:ngsi-ld:Thing:1",
        "type": "Thing",
        "dropped": {"type": "Bogus"},
        "nulled": [null, {"@foo": 1}],
        "kept": {"type": "Property", "value": 2}
    }));
    pretty_assertions::assert_eq!(attribute_names(&read), ["kept"]);
}

#[test]
fn a_sub_attribute_the_context_maps_to_null_is_left_unread() {
    let read = entity(&json!({
        "id": "urn:ngsi-ld:Thing:1",
        "type": "Thing",
        "kept": {"type": "Property", "value": 2, "dropped": {"type": "Property"}, "nulled": {"type": "Bogus"}}
    }));
    assert!(only_instance(&read, "kept").common().sub_attributes.is_empty());
}

/// An inline entity of a Relationship is an entity, its attribute names read
/// as an entity's are.
#[test]
fn an_attribute_of_an_inline_entity_the_context_maps_to_null_is_left_unread() {
    let read = entity(&json!({
        "id": "urn:ngsi-ld:Thing:1",
        "type": "Thing",
        "link": {
            "type": "Relationship",
            "object": "urn:ngsi-ld:Thing:2",
            "entity": {"id": "urn:ngsi-ld:Thing:2", "type": "Thing", "dropped": {"type": "Bogus"}, "kept": {"type": "Property", "value": 1}}
        }
    }));
    let Attribute::Relationship(link) = only_instance(&read, "link") else {
        panic!("a Relationship");
    };
    let inline = link.entity.as_ref().expect("the inline entity");
    pretty_assertions::assert_eq!(inline.iter().map(attribute_names).collect::<Vec<_>>(), [["kept"]]);
}

/// Clause 5.5.12: a merge removes what its fragment writes, and a member
/// expansion drops writes nothing.
#[test]
fn a_merge_fragment_member_the_context_maps_to_null_is_left_unread() {
    let body = json!({"dropped": 7, "nulled": "urn:ngsi-ld:null", "kept": {"type": "Property", "value": 3, "dropped": "urn:ngsi-ld:null"}});
    let read = <EntityPatch<MergeMember>>::from_request_text(body.to_string().as_bytes(), null_mapping_terms().reading()).expect("the fragment reads");
    pretty_assertions::assert_eq!(read.attrs.keys().map(AttributeName::as_str).collect::<Vec<_>>(), ["kept"]);
    let Some(MergeMember::Single(kept)) = read.attrs.get("kept") else {
        panic!("one instance of kept");
    };
    assert!(kept.sub_attributes.is_empty());
}

#[test]
fn a_written_temporal_evolution_attribute_the_context_maps_to_null_is_left_unread() {
    let body = json!({
        "id": "urn:ngsi-ld:Thing:1",
        "type": "Thing",
        "dropped": [{"type": "Property", "value": 1, "observedAt": "2026-01-01T00:00:00Z"}],
        "nulled": {"type": "Bogus"},
        "kept": [{"type": "Property", "value": 2, "observedAt": "2026-01-01T00:00:00Z"}]
    });
    let read = WrittenTemporalEntity::from_request_text(body.to_string().as_bytes(), null_mapping_terms().reading()).expect("the evolution reads");
    pretty_assertions::assert_eq!(read.attrs.keys().map(AttributeName::as_str).collect::<Vec<_>>(), ["kept"]);
}

#[test]
fn a_temporal_evolution_attribute_the_context_maps_to_null_is_left_unread() {
    let body = json!({
        "id": "urn:ngsi-ld:Thing:1",
        "type": "Thing",
        "dropped": [{"type": "Bogus"}],
        "kept": [{"type": "Property", "value": 2, "observedAt": "2026-01-01T00:00:00Z"}]
    });
    let text = RawJson::validated(body.to_string()).expect("the body is JSON");
    let read = TemporalEntity::from_node(null_mapping_terms().reading().read(text.piece())).expect("the evolution reads");
    pretty_assertions::assert_eq!(read.attrs.keys().map(AttributeName::as_str).collect::<Vec<_>>(), ["kept"]);
}

/// Under the Core `@context` alone the same names are terms like any other.
#[test]
fn a_name_no_context_maps_to_null_is_read() {
    let body = json!({"id": "urn:ngsi-ld:Thing:1", "type": "Thing", "dropped": {"type": "Property", "value": 1}});
    let read = <Entity>::from_request_text(body.to_string().as_bytes(), ContextTerms::keyword_spellings().reading()).expect("the entity reads");
    pretty_assertions::assert_eq!(attribute_names(&read), ["dropped"]);
}
