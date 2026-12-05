//! A `valueType`, `objectType` or `vocab` names a type or a vocabulary term
//! by the absolute IRI it expands to, so one that expands to anything else is
//! refused on both expansion paths rather than stored as a name that reads back
//! as another (clause 4.6.2).

use crate::{
    expansion_fixture::{FixtureFailure, engine, entity},
    normalization::Normalization,
};
use andromeda_ngsi_ld_entity::{member_shape::MemberShape, refusal::EntityRefusal};
use andromeda_ngsi_ld_lexicon::reference::NgsiLdReferenceError;
use serde_json::{Value, json};

/// Values whose expansion under `{"ex": "http://example.org/"}` is no absolute
/// IRI: an IRI admits no `{` and no `%` that two hexadecimal digits do not
/// follow (IETF RFC 3987).
const UNEXPANDABLE_VALUES: [&str; 4] = ["ex:a{b", "ex:%", "urn:x:{", "https://example.org/{"];

/// The refusal of an entity whose attribute `name` is `attribute`.
async fn refusal_of(name: &str, attribute: Value) -> EntityRefusal {
    entity(
        &engine(),
        json!({"@context": {"ex": "http://example.org/"}, "id": "urn:ngsi-ld:Thing:r", "type": "Thing", name: attribute}),
        Normalization::Entity,
    )
    .await
    .expect("the fixture expands")
    .refusal()
}

/// Whether `refusal` refuses the `member` of an attribute as an expansion that
/// is no absolute IRI.
fn refuses_as_not_absolute(refusal: &EntityRefusal, expected: MemberShape) -> bool {
    matches!(refusal, EntityRefusal::Reference { member, source: NgsiLdReferenceError::NotAbsolute, .. } if *member == expected)
}

#[tokio::test]
async fn an_object_type_that_expands_to_no_iri_is_refused() {
    for value in UNEXPANDABLE_VALUES {
        let refusal = refusal_of("r", json!({"type": "Relationship", "object": "urn:ngsi-ld:Thing:o", "objectType": value})).await;
        assert!(refuses_as_not_absolute(&refusal, MemberShape::ObjectType), "{value}: {refusal:?}");
    }
}

#[tokio::test]
async fn a_vocab_that_expands_to_no_iri_is_refused() {
    for value in UNEXPANDABLE_VALUES {
        let refusal = refusal_of("v", json!({"type": "VocabProperty", "vocab": value})).await;
        assert!(refuses_as_not_absolute(&refusal, MemberShape::Vocab), "{value}: {refusal:?}");
    }
}

#[tokio::test]
async fn a_value_type_that_expands_to_no_iri_is_refused() {
    for value in UNEXPANDABLE_VALUES {
        let refusal = refusal_of("p", json!({"type": "Property", "value": 1, "valueType": value})).await;
        assert!(refuses_as_not_absolute(&refusal, MemberShape::ValueType), "{value}: {refusal:?}");
    }
}

/// Tables 5.2.4-1, 5.2.6-1 and 5.2.37-1: an `id`, an `object`, a `datasetId`
/// and an `objectList` entry are URIs, so a relative reference is refused by
/// the typed request before either expansion runs, whether or not the request
/// context sets a `@base` to resolve it against.
#[tokio::test]
async fn a_relative_identifier_is_refused_before_expansion_with_or_without_a_base() {
    let attributes = [
        ("id", json!("e1")),
        ("owner", json!({"type": "Relationship", "object": "e2"})),
        ("owner", json!({"type": "Relationship", "object": "urn:ngsi-ld:Thing:o", "datasetId": "d1"})),
        ("route", json!({"type": "ListRelationship", "objectList": [{"object": "s1"}]})),
        ("route", json!({"type": "ListRelationship", "objectList": ["s1"]})),
    ];
    for context in [None, Some(json!([{"@base": "http://example.org/things/"}]))] {
        for (name, member) in &attributes {
            let mut body = json!({"id": "urn:ngsi-ld:Thing:r", "type": "Thing"});
            body[*name] = member.clone();
            if let Some(context) = &context {
                body["@context"] = context.clone();
            }
            let outcome = entity(&engine(), body, Normalization::Entity).await;
            assert!(matches!(outcome, Err(FixtureFailure::NotTyped(_))), "{name} under {context:?}");
        }
    }
}

#[tokio::test]
async fn an_object_type_and_a_vocab_naming_a_term_or_an_iri_still_expand() {
    let document = entity(
        &engine(),
        json!({
            "@context": {"ex": "http://example.org/"},
            "id": "urn:ngsi-ld:Thing:r",
            "type": "Thing",
            "r": {"type": "Relationship", "object": "urn:ngsi-ld:Thing:o", "objectType": ["ex:Building", "Building", "urn:x:y"]},
            "v": {"type": "VocabProperty", "vocab": ["ex:commercial", "https://example.org/a"]}
        }),
        Normalization::Entity,
    )
    .await
    .expect("the fixture expands")
    .agreed();
    assert_eq!(document.attributes().len(), 2);
}

/// IETF RFC 3987 bounds no port, so an IRI whose port passes 65535, which no
/// URL parser admits, is an absolute IRI all the same.
#[tokio::test]
async fn a_reference_that_is_an_absolute_iri_but_no_url_expands() {
    let document = entity(
        &engine(),
        json!({
            "id": "urn:ngsi-ld:Thing:r",
            "type": "Thing",
            "r": {"type": "Relationship", "object": "urn:ngsi-ld:Thing:o", "objectType": "http://example.org:99999/Building"},
            "v": {"type": "VocabProperty", "vocab": "http://example.org:99999/commercial"},
            "p": {"type": "Property", "value": 1, "valueType": "http://example.org:99999/Number"}
        }),
        Normalization::Entity,
    )
    .await
    .expect("the fixture expands")
    .agreed();
    assert_eq!(document.attributes().len(), 3);
}
