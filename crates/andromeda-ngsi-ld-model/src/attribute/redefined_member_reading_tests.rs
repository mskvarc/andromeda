//! A member written under a term that redefines its core term is placed as
//! the core member and held as written, never judged by the typed read
//! (clause 5.5.7): its value is whatever JSON-LD 1.1 expansion makes of it
//! under the term, which the JSON-LD processor decides.

use crate::{
    attribute::{
        geo_property_value::GeoPropertyValue,
        instance::{Attribute, AttributeValue},
        member_reading::MemberReading,
        value_member::ValueMember,
    },
    entity::Entity,
    request_body::RequestBody,
    temporal::written_temporal_entity::WrittenTemporalEntity,
};
use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_representation::{
    compact_node::context_reading::ContextReading,
    container_terms::ContainerTerms,
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::ExpansionKeyTerms,
    redefined_members::RedefinedMembers,
};
use sonic_rs::{Value, json};

/// The terms of a context defining `t` faithfully for `object`, and
/// redefining `value`, `object`, `observedAt`, `coordinates`, `scope` and
/// `location` under the terms `v`, `ro`, `at`, `c`, `sc` and `loc`.
fn redefining_terms() -> ContextTerms {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("t", "object");
    for (term, core) in [
        ("v", "value"),
        ("ro", "object"),
        ("at", "observedAt"),
        ("c", "coordinates"),
        ("sc", "scope"),
        ("loc", "location"),
    ] {
        aliases.redefine(term, core);
    }
    ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone())
}

/// The one instance `member` is, read through `reading`.
fn instance(member: &Value, reading: ContextReading<'_>) -> Attribute {
    let text = RawJson::validated(member.to_string()).expect("the member is JSON");
    match <AttributeValue as MemberReading>::from_node("member", reading.read(text.piece())) {
        Ok(AttributeValue::Single(instance)) => *instance,
        other => panic!("one instance: {other:?} from {member}"),
    }
}

/// The members `held` holds, each as its core member, its key and its JSON.
fn held(held: &RedefinedMembers) -> Vec<(&'static str, String, Value)> {
    held.iter()
        .map(|member| {
            let value = sonic_rs::from_str(member.value().piece().text()).expect("JSON");
            (member.core(), member.key().as_str().to_owned(), value)
        })
        .collect()
}

#[test]
fn a_value_under_a_redefining_term_is_held_as_written_and_its_value_member_marked() {
    let terms = redefining_terms();
    let read = instance(&json!({"type": "Property", "v": [1], "observedAt": "2020-01-01T00:00:00Z"}), terms.reading());
    let Attribute::Property(property) = &read else {
        panic!("a Property: {read:?}");
    };
    assert!(property.value.is_redefined(), "{read:?}");
    pretty_assertions::assert_eq!(held(&property.common.redefined), vec![("value", "v".to_owned(), json!([1]))]);
    assert!(property.common.observed_at.is_some());
    assert!(read.held_value().is_some());
    pretty_assertions::assert_eq!(
        sonic_rs::to_string(&read)
            .and_then(|text| sonic_rs::from_str::<Value>(&text))
            .expect("the instance renders"),
        json!({"type": "Property", "observedAt": "2020-01-01T00:00:00Z", "v": [1]})
    );
}

/// A typed value no typed read admits (a term name for `object`, a map for
/// `observedAt`) is held, not refused, when it is written under a redefining
/// term: the processor reads it under the term.
#[test]
fn a_member_no_typed_read_admits_is_held_under_a_redefining_term_and_not_refused() {
    let terms = redefining_terms();
    let read = instance(
        &json!({"type": "Relationship", "ro": "Building", "at": {"@none": "2020-01-01T00:00:00Z"}}),
        terms.reading(),
    );
    let Attribute::Relationship(relationship) = &read else {
        panic!("a Relationship: {read:?}");
    };
    assert!(relationship.object.is_redefined());
    assert!(relationship.common.observed_at.is_none());
    pretty_assertions::assert_eq!(
        held(&relationship.common.redefined),
        vec![
            ("observedAt", "at".to_owned(), json!({"@none": "2020-01-01T00:00:00Z"})),
            ("object", "ro".to_owned(), json!("Building"))
        ]
    );
}

/// A member a faithful term writes is read as the core member, and the
/// family's value member keeps the value read when a redefining term writes
/// the same core member beside it.
#[test]
fn a_faithful_member_is_read_and_a_redefined_twin_is_held_beside_it() {
    let terms = redefining_terms();
    let read = instance(
        &json!({"type": "Relationship", "t": "urn:ngsi-ld:T:1", "ro": "urn:ngsi-ld:T:2"}),
        terms.reading(),
    );
    let Attribute::Relationship(relationship) = &read else {
        panic!("a Relationship: {read:?}");
    };
    pretty_assertions::assert_eq!(
        relationship.object.read().map(|object| object.iter().map(AsRef::as_ref).collect::<Vec<&str>>()),
        Some(vec!["urn:ngsi-ld:T:1"])
    );
    pretty_assertions::assert_eq!(
        held(&relationship.common.redefined),
        vec![("object", "ro".to_owned(), json!("urn:ngsi-ld:T:2"))]
    );
}

/// An `objectList` whose entry, or a geometry whose `coordinates`, is
/// written under a redefining term is held whole under its core key: the
/// processor decides the typed member under the terms it is written with.
#[test]
fn a_typed_member_holding_a_redefined_member_is_held_whole_under_its_core_key() {
    let terms = redefining_terms();
    let list = instance(&json!({"type": "ListRelationship", "objectList": [{"ro": "Building"}]}), terms.reading());
    let Attribute::ListRelationship(list) = &list else {
        panic!("a ListRelationship: {list:?}");
    };
    assert!(list.object_list.is_redefined());
    pretty_assertions::assert_eq!(
        held(&list.common.redefined),
        vec![("objectList", "objectList".to_owned(), json!([{"ro": "Building"}]))]
    );
    for written in [
        json!({"type": "GeoProperty", "value": {"type": "Point", "c": [1, 2]}}),
        json!({"type": "Point", "c": [1, 2]}),
    ] {
        let geo = instance(&written, terms.reading());
        let Attribute::GeoProperty(geo) = &geo else {
            panic!("a GeoProperty: {geo:?}");
        };
        assert!(geo.value.is_redefined(), "{written}");
        pretty_assertions::assert_eq!(
            held(&geo.common.redefined),
            vec![("value", "value".to_owned(), json!({"type": "Point", "c": [1, 2]}))]
        );
    }
    let plain = instance(
        &json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}),
        terms.reading(),
    );
    let Attribute::GeoProperty(plain) = &plain else {
        panic!("a GeoProperty: {plain:?}");
    };
    assert!(matches!(plain.value, ValueMember::Read(GeoPropertyValue::Geometry(_))));
}

/// The entity's own members and an attribute named by a redefining term are
/// held on the entity as written.
#[test]
fn an_entity_member_under_a_redefining_term_is_held_on_the_entity() {
    let terms = redefining_terms();
    let body = json!({
        "id": "urn:ngsi-ld:Thing:held",
        "type": "Thing",
        "sc": {"@none": "/a/b"},
        "loc": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}},
        "speed": {"type": "Property", "value": 1}
    });
    let entity = Entity::<AttributeValue>::from_request_text(body.to_string().as_bytes(), terms.reading()).expect("the body reads");
    assert!(entity.scope.is_none() && entity.location.is_none());
    pretty_assertions::assert_eq!(
        held(&entity.redefined),
        vec![
            (
                "location",
                "loc".to_owned(),
                json!({"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}})
            ),
            ("scope", "sc".to_owned(), json!({"@none": "/a/b"}))
        ]
    );
    assert!(entity.attrs.contains_key("speed"));
}

/// Clause 4.5.9: an attribute object holding its family's plural member
/// stands for the instances its pairs make. Under a faithful term for
/// `hasValues` the pairs unfold; under a term redefining it the member is no
/// plural member, the object is read as one instance holding it as written,
/// and that instance has no value member.
#[test]
fn a_plural_member_under_a_redefining_term_is_no_simplified_attribute() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("vs", "values");
    aliases.redefine("vals", "values");
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
    let evolution = |plural: &str| {
        let body = json!({"id": "urn:ngsi-ld:Thing:plural", "type": "Thing", "speed": {"type": "Property", plural: [[1, "2020-01-01T00:00:00Z"]]}});
        WrittenTemporalEntity::from_request_text(body.to_string().as_bytes(), terms.reading())
    };
    let unfolded = evolution("vs").expect("the pairs unfold");
    pretty_assertions::assert_eq!(unfolded.attrs.values().map(Vec::len).collect::<Vec<_>>(), vec![1]);
    let refused = evolution("vals").expect_err("an instance without a value is refused").to_string();
    assert!(refused.contains("'value' is missing"), "{refused}");
}

/// A context without a redefining term holds nothing: every member is read.
#[test]
fn a_context_without_a_redefining_term_holds_nothing() {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.alias("v", "value");
    let terms = ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone());
    let read = instance(&json!({"type": "Property", "v": [1]}), terms.reading());
    let Attribute::Property(property) = &read else {
        panic!("a Property: {read:?}");
    };
    assert!(property.common.redefined.is_empty() && !property.value.is_redefined());
}
