//! The expanded name of every member, as both expansion paths read it into
//! the written document: attribute names, the members of an instance,
//! sub-attributes, two keys expanding to one name, a key expansion drops, the
//! members of a structured value and the foreign members of a geometry, and
//! an expanded name no attribute name is.

use crate::{
    expansion_fixture::{engine, entity},
    normalization::Normalization,
    typed_expansion::TypedExpansion,
};
use sonic_rs::{Value, json};

/// What `body` expands to on both paths: the document both agree on, the
/// refusal both agree on, or the two outcomes where they part.
async fn outcome(body: Value) -> String {
    let both = entity(&engine(), body, Normalization::Entity).await.expect("the fixture expands");
    match (both.typed, both.processor) {
        (Ok(TypedExpansion::Expanded(typed)), Ok(processor)) => {
            pretty_assertions::assert_eq!(typed, processor, "the typed walk and the processor disagree");
            format!("{typed:?}")
        }
        (Err(typed), Err(processor)) => {
            pretty_assertions::assert_eq!(typed.to_string(), processor.to_string());
            format!("refused: {processor}")
        }
        (typed, processor) => format!("typed: {typed:?}, processor: {processor:?}"),
    }
}

#[tokio::test]
async fn golden_expanded_member_names_are_read_alike_on_both_paths() {
    let long = format!("https://example.org/{}", "n".repeat(1_024));
    let bodies = [
        json!({
            "id": "urn:ngsi-ld:Vehicle:1",
            "type": "Vehicle",
            "speed": {
                "type": "Property",
                "value": 1.5,
                "observedAt": "2026-01-01T00:00:00Z",
                "unitCode": "KMH",
                "datasetId": "urn:ngsi-ld:Dataset:a",
                "accuracy": {"type": "Property", "value": 0.1}
            },
            "https://uri.etsi.org/ngsi-ld/default-context/speed": {"type": "Property", "value": 2, "datasetId": "urn:ngsi-ld:Dataset:b"},
            "owner": {"type": "Relationship", "object": "urn:ngsi-ld:Person:1", "objectType": "Person"}
        }),
        json!({
            "id": "urn:ngsi-ld:Shop:1",
            "type": "Shop",
            "address": {"type": "Property", "value": {"street name": "Main", "nested": {"b": 1, "a": [{"x y": true}]}}}
        }),
        json!({
            "id": "urn:ngsi-ld:Parcel:1",
            "type": "Parcel",
            "area": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2], "title": "x", "https://example.org/full": 3}}
        }),
        json!({
            "id": "urn:ngsi-ld:Thing:1",
            "type": "Thing",
            "dropped": {"type": "Property", "value": 1},
            "kept": {"type": "Property", "value": 2},
            "@context": {"dropped": null, "kept": "https://example.org/kept"}
        }),
        json!({
            "id": "urn:ngsi-ld:Thing:1",
            "type": "Thing",
            "kept": {"type": "Property", "value": {"dropped": 1, "x": 2}},
            "@context": {"dropped": null, "kept": "https://example.org/kept"}
        }),
        json!({
            "id": "urn:ngsi-ld:Thing:1",
            "type": "Thing",
            "long": {"type": "Property", "value": 1},
            "@context": {"long": long}
        }),
        json!({
            "id": "urn:ngsi-ld:Thing:1",
            "type": "Thing",
            "kept": {"type": "Property", "value": 1, "long": {"type": "Property", "value": 2}},
            "@context": {"long": long}
        }),
    ];
    let expected: [&str; 7] = [
        r#"EntityDocument { id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Vehicle:1))))), types: [EntityTypeName("https://uri.etsi.org/ngsi-ld/default-context/Vehicle")], scope: None, expires_at: None, attributes: {AttributeName("https://uri.etsi.org/ngsi-ld/default-context/speed"): Instances([InstanceDocument { family: Some(Property), dataset_id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Dataset:b))))), value: Set(Value([Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=0, digits=[2]))), annotation: None })])), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }, InstanceDocument { family: Some(Property), dataset_id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Dataset:a))))), value: Set(Value([Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=1, digits=[15]))), annotation: None })])), observed_at: Some(Set(NgsiLdDateTime(2026-01-01T00:00:00Z))), expires_at: None, unit_code: Some(Set(Kmh)), value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {AttributeName("https://uri.etsi.org/ngsi-ld/default-context/accuracy"): Instances([InstanceDocument { family: Some(Property), dataset_id: None, value: Set(Value([Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=1, digits=[1]))), annotation: None })])), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }])} }]), AttributeName("https://uri.etsi.org/ngsi-ld/default-context/owner"): Instances([InstanceDocument { family: Some(Relationship), dataset_id: None, value: Set(Object(NonEmpty([Uri(Urn(Urn(urn:ngsi-ld:Person:1)))]))), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: Some(Set([NgsiLdReference("https://uri.etsi.org/ngsi-ld/default-context/Person")])), created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }])} }"#,
        r#"EntityDocument { id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Shop:1))))), types: [EntityTypeName("https://uri.etsi.org/ngsi-ld/default-context/Shop")], scope: None, expires_at: None, attributes: {AttributeName("https://uri.etsi.org/ngsi-ld/default-context/address"): Instances([InstanceDocument { family: Some(Property), dataset_id: None, value: Set(Value([Node(ValueNode { id: None, types: [], members: {ExpandedValueName("https://uri.etsi.org/ngsi-ld/default-context/nested"): Values([Node(ValueNode { id: None, types: [], members: {ExpandedValueName("https://uri.etsi.org/ngsi-ld/default-context/a"): Values([Node(ValueNode { id: None, types: [], members: {ExpandedValueName("https://uri.etsi.org/ngsi-ld/default-context/x y"): Values([Literal(Literal { value: Boolean(true), annotation: None })])} })]), ExpandedValueName("https://uri.etsi.org/ngsi-ld/default-context/b"): Values([Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=0, digits=[1]))), annotation: None })])} })]), ExpandedValueName("https://uri.etsi.org/ngsi-ld/default-context/street name"): Values([Literal(Literal { value: String("Main"), annotation: None })])} })])), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }])} }"#,
        r#"EntityDocument { id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Parcel:1))))), types: [EntityTypeName("https://uri.etsi.org/ngsi-ld/default-context/Parcel")], scope: None, expires_at: None, attributes: {AttributeName("https://uri.etsi.org/ngsi-ld/default-context/area"): Instances([InstanceDocument { family: Some(GeoProperty), dataset_id: None, value: Set(Geometry(Geometry(GeometryValue { form: Point(Position { longitude: 1.0, latitude: 2.0, altitude: None }), members: Some(ExpandedGeoJsonMembers { id: None, bbox: None, foreign: {ExpandedValueName("https://example.org/full"): [Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=0, digits=[3]))), annotation: None })], ExpandedValueName("http://purl.org/dc/terms/title"): [Literal(Literal { value: String("x"), annotation: None })]} }) }))), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }])} }"#,
        r#"EntityDocument { id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Thing:1))))), types: [EntityTypeName("https://uri.etsi.org/ngsi-ld/default-context/Thing")], scope: None, expires_at: None, attributes: {AttributeName("https://example.org/kept"): Instances([InstanceDocument { family: Some(Property), dataset_id: None, value: Set(Value([Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=0, digits=[2]))), annotation: None })])), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }])} }"#,
        r#"EntityDocument { id: Some(Identifier(Uri(Urn(Urn(urn:ngsi-ld:Thing:1))))), types: [EntityTypeName("https://uri.etsi.org/ngsi-ld/default-context/Thing")], scope: None, expires_at: None, attributes: {AttributeName("https://example.org/kept"): Instances([InstanceDocument { family: Some(Property), dataset_id: None, value: Set(Value([Node(ValueNode { id: None, types: [], members: {ExpandedValueName("https://uri.etsi.org/ngsi-ld/default-context/x"): Values([Literal(Literal { value: Number(JsonNumber(BigDecimal(sign=Plus, scale=0, digits=[2]))), annotation: None })])} })])), observed_at: None, expires_at: None, unit_code: None, value_type: None, object_types: None, created_at: None, modified_at: None, deleted_at: None, instance_id: None, proof_seals: WrittenSeals { entity_id: None, entity_types: None }, sub_attributes: {} }])} }"#,
        "refused: invalid expanded attribute name: an identifier of 1044 bytes exceeds the 1024 bytes an identifier may occupy",
        "refused: invalid expanded attribute name: an identifier of 1044 bytes exceeds the 1024 bytes an identifier may occupy",
    ];
    let mut outcomes = Vec::with_capacity(bodies.len());
    for body in bodies {
        outcomes.push(outcome(body).await);
    }
    pretty_assertions::assert_eq!(outcomes, expected);
}
