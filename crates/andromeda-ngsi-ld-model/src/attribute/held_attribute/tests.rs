//! An attribute written under a term that redefines the core attribute it
//! stands for is held with each geometry string in it read as the object it
//! encodes (clauses 4.7.2 and 5.5.7), and otherwise as written.

use crate::{
    attribute::{
        held_attribute::hold_untyped_as_geo_property,
        instance::{Attribute, AttributeValue},
        merge_member::MergeMember,
    },
    entity::{Entity, EntityPatch},
    node_refusal::NodeReadError,
};
use andromeda_json_literal::raw_json::RawJson;
use andromeda_ngsi_ld_number::json_value::json_pointer::{JsonPointer, PathSegment};
use andromeda_ngsi_ld_representation::{
    container_terms::ContainerTerms,
    context_terms::ContextTerms,
    core_term_aliases::CoreTermAliases,
    expansion_key_terms::ExpansionKeyTerms,
    redefined_members::RedefinedMembers,
};
use sonic_rs::{JsonValueMutTrait, Value, json};

/// The terms of a context redefining `location` under `loc` and `value`
/// under `v`.
fn terms() -> ContextTerms {
    let mut aliases = CoreTermAliases::keyword_spellings().clone();
    aliases.redefine("loc", "location");
    aliases.redefine("v", "value");
    ContextTerms::new(aliases, ContainerTerms::none(), ExpansionKeyTerms::core().clone())
}

/// A Polygon with a `bbox`, an `id` and a foreign member, its members in the
/// order the geometry writes them.
fn plot() -> Value {
    json!({
        "type": "Polygon",
        "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]],
        "bbox": [0, 0, 1, 1],
        "id": "urn:ngsi-ld:Geometry:plot",
        "title": "plot"
    })
}

/// The JSON text of `value`.
fn raw(value: &Value) -> RawJson {
    RawJson::validated(value.to_string()).expect("the fixture is JSON")
}

/// The members `held` holds, each as its key and its JSON.
fn held(held: &RedefinedMembers) -> Vec<(String, Value)> {
    held.iter()
        .map(|member| {
            (
                member.key().as_str().to_owned(),
                sonic_rs::from_str(member.value().piece().text()).expect("JSON"),
            )
        })
        .collect()
}

/// The Thing written with `member` under `key`, read under [`terms`].
fn entity(key: &str, member: Value) -> Result<Entity<AttributeValue>, NodeReadError> {
    let mut body = json!({"id": "urn:ngsi-ld:Thing:held", "type": "Thing"});
    body.as_object_mut().expect("an object").insert(&key, member);
    let text = raw(&body);
    Entity::from_node(terms().reading().read(text.piece()))
}

/// The merge fragment writing `member` under `key`, read under [`terms`].
fn patch(key: &str, member: Value) -> EntityPatch<MergeMember> {
    let mut body = json!({});
    body.as_object_mut().expect("an object").insert(&key, member);
    let text = raw(&body);
    EntityPatch::from_node(terms().reading().read(text.piece())).expect("the fragment reads")
}

/// Clauses 4.7.2 and 5.5.7: a `location` held whole under a redefining term
/// holds the geometry its string encodes, bare or as a value object, as the
/// object written there would be held, its `bbox`, `id` and foreign member
/// kept, in an entity and in a merge fragment.
#[test]
fn a_held_location_holds_its_geometry_string_as_the_object_it_encodes() {
    let object = plot();
    let text = object.to_string();
    let attribute = |value: Value| json!({"type": "GeoProperty", "value": value, "observedAt": "2022-08-09T18:25:02Z"});
    let expected = vec![("loc".to_owned(), attribute(object.clone()))];
    for value in [json!(text), json!({"@value": text}), json!({"@value": text, "@language": "fr"}), object] {
        let read = entity("loc", attribute(value.clone())).expect("the entity reads");
        pretty_assertions::assert_eq!(held(&read.redefined), expected, "{value}");
        pretty_assertions::assert_eq!(held(&patch("loc", attribute(value.clone())).redefined), expected, "{value}");
    }
}

/// Clauses 4.5.5 and 4.5.6: every instance of a held multi-attribute, and
/// every `GeoProperty` sub-attribute of one, holds its geometry string as the
/// object it encodes, a value held under a redefining term under that term.
#[test]
fn every_instance_and_sub_attribute_of_a_held_location_holds_its_geometry_as_an_object() {
    let object = plot();
    let instances = |value: &Value| {
        json!([
            {"type": "GeoProperty", "value": value},
            {"type": "GeoProperty", "datasetId": "urn:ngsi-ld:Dataset:gps", "v": value, "outline": {"type": "GeoProperty", "value": value}}
        ])
    };
    let read = entity("loc", instances(&json!(object.to_string()))).expect("the entity reads");
    pretty_assertions::assert_eq!(held(&read.redefined), vec![("loc".to_owned(), instances(&object))]);
}

/// Clause 4.5.6: a sub-attribute written under a term that redefines a core
/// attribute is held whole on its instance, with its geometry string held as
/// the object it encodes, whether the instance is an attribute's or a merge
/// fragment's.
#[test]
fn a_held_sub_attribute_holds_its_geometry_string_as_the_object_it_encodes() {
    let object = plot();
    let site = |value: Value| json!({"type": "Property", "value": 1, "loc": {"type": "GeoProperty", "value": value}});
    let expected = vec![("loc".to_owned(), json!({"type": "GeoProperty", "value": object}))];
    let read = entity("site", site(json!(object.to_string()))).expect("the entity reads");
    let Some(AttributeValue::Single(instance)) = read.attrs.get("site") else {
        panic!("one site: {read:?}");
    };
    let Attribute::Property(property) = instance.as_ref() else {
        panic!("a Property: {instance:?}");
    };
    pretty_assertions::assert_eq!(held(&property.common.redefined), expected);
    let fragment = patch("site", site(json!(object.to_string())));
    let Some(MergeMember::Single(instance)) = fragment.attrs.get("site") else {
        panic!("one site: {fragment:?}");
    };
    pretty_assertions::assert_eq!(held(&instance.redefined), expected);
}

/// A held attribute holding no geometry string is held as it was written,
/// its members under the names written: a geometry object, and the String
/// of a Property naming no `type`, which clause 4.5.2.3 reads as a Property
/// whatever its text.
#[test]
fn a_held_attribute_holding_no_geometry_string_is_held_as_written() {
    for written in [
        json!({"@type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}}),
        json!({"value": plot().to_string()}),
    ] {
        let read = entity("loc", written.clone()).expect("the entity reads");
        pretty_assertions::assert_eq!(held(&read.redefined), vec![("loc".to_owned(), written)]);
    }
}

/// Clause 4.7.2 accepts the string "if and only if" it encodes a geometry, so
/// a held string that encodes none is refused at its value.
#[test]
fn a_held_geometry_string_that_encodes_no_geometry_is_refused_at_its_value() {
    let refused = entity("loc", json!({"type": "GeoProperty", "value": "POINT(1 2)"})).expect_err("no JSON text");
    let NodeReadError::Refused(refused) = refused;
    pretty_assertions::assert_eq!(
        refused.path,
        JsonPointer::from_walk(&[PathSegment::Member("location"), PathSegment::Member("value")])
    );
}

/// A held attribute read as a bare Attribute Fragment holds its geometry
/// string as the object it encodes too.
#[test]
fn a_held_fragment_member_holds_its_geometry_string_as_the_object_it_encodes() {
    let object = plot();
    let text = raw(&json!({"loc": {"type": "GeoProperty", "value": object.to_string()}}));
    let fragment = EntityPatch::<MergeMember>::from_fragment_node(terms().reading().read(text.piece())).expect("the fragment reads");
    pretty_assertions::assert_eq!(
        held(&fragment.redefined),
        vec![("loc".to_owned(), json!({"type": "GeoProperty", "value": object}))]
    );
}

/// Clauses 5.5.8 and 5.5.12 keep the type of the attribute a fragment naming
/// none updates: read against a `GeoProperty` the target holds, a held
/// instance naming no `type` with a String `value` is held as a `GeoProperty`
/// naming its family, its String as the geometry object it encodes, while an
/// instance naming its family keeps it.
#[test]
fn a_held_untyped_string_read_against_a_geo_property_is_held_as_its_geometry_object() {
    let object = plot();
    let text = object.to_string();
    for (written, expected) in [
        (json!({"value": text}), json!({"type": "GeoProperty", "value": object})),
        (json!({"value": {"@value": text}}), json!({"type": "GeoProperty", "value": object})),
        (json!({"type": "Property", "value": text}), json!({"type": "Property", "value": text})),
    ] {
        let mut fragment = patch("loc", written.clone());
        let terms = terms();
        for member in fragment.redefined.iter_mut() {
            hold_untyped_as_geo_property(member, terms.reading()).expect("the member is ready");
        }
        pretty_assertions::assert_eq!(held(&fragment.redefined), vec![("loc".to_owned(), expected)], "{written}");
    }
}

/// A held String naming no `type` that encodes no geometry is refused at its
/// value once it is read against a `GeoProperty`.
#[test]
fn a_held_untyped_string_encoding_no_geometry_is_refused_against_a_geo_property() {
    let mut fragment = patch("loc", json!({"value": "POINT(1 2)"}));
    let terms = terms();
    let refused = fragment
        .redefined
        .iter_mut()
        .map(|member| hold_untyped_as_geo_property(member, terms.reading()))
        .collect::<Result<Vec<_>, _>>()
        .expect_err("no JSON text");
    pretty_assertions::assert_eq!(
        refused.path,
        JsonPointer::from_walk(&[PathSegment::Member("location"), PathSegment::Member("value")])
    );
}
