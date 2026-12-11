//! Pins the bytes one rich entity is written as in each representation.

use crate::{
    context::ResponseContext,
    entity_response::{EntityBody, EntityPayload},
    response::ResponseRenderer,
};
use andromeda_http_headers::media_type::ResponseMediaType;
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_model::entity::Entity;
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use pretty_assertions::assert_eq;

/// An entity carrying a Property with spelled numbers, a `LanguageProperty`, a `JsonProperty` with nested
/// members, a `GeoProperty` Polygon, a Relationship with a `datasetId` and a sub-attribute.
pub(crate) const RICH_ENTITY: &str = r#"{
    "id": "urn:ngsi-ld:Building:rich",
    "type": "Building",
    "speed": {
        "type": "Property",
        "value": 12.50,
        "unitCode": "KMH",
        "observedAt": "2025-01-01T00:00:01Z",
        "accuracy": {"type": "Property", "value": 1E-7}
    },
    "huge": {"type": "Property", "value": 18446744073709551616},
    "street": {"type": "LanguageProperty", "languageMap": {"fr": "Grand Place", "nl": "Grote Markt", "@none": "Market"}},
    "config": {"type": "JsonProperty", "json": {"z": [1, 2.0, {"y": null}], "a": {"b": {"c": true}}, "s": "é\n"}},
    "location": {"type": "GeoProperty", "value": {"type": "Polygon", "coordinates": [[[0.0, 0.0], [2.5, 0.0], [2.5, 2.5], [0.0, 0.0]]]}},
    "owner": {"type": "Relationship", "object": "urn:ngsi-ld:Person:1", "datasetId": "urn:ngsi-ld:Dataset:o"}
}"#;

/// The entity [`RICH_ENTITY`] spells.
pub(crate) fn rich_entity() -> Entity {
    sonic_rs::from_str(RICH_ENTITY).expect("a rich entity")
}

fn embedded() -> ResponseContext {
    ResponseContext::Body(
        JsonLiteral::admit(r#"["https://example.org/ctx.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"]"#).expect("a context"),
    )
}

fn written(media_type: ResponseMediaType, format: ResponseFormat) -> String {
    let entity = rich_entity();
    let mut written = Vec::new();
    ResponseRenderer::new(media_type, embedded())
        .with_format(format)
        .with_entities(EntityPayload::Single(EntityBody::new(&entity, None)), None)
        .render_into(&mut written)
        .expect("the entity is written");
    String::from_utf8(written).expect("a JSON body is UTF-8")
}

#[test]
fn golden_rich_entity_normalized() {
    assert_eq!(
        written(ResponseMediaType::JsonLd, ResponseFormat::Normalized),
        r#"{"@context":["https://example.org/ctx.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"],"id":"urn:ngsi-ld:Building:rich","type":"Building","speed":{"type":"Property","value":12.5,"unitCode":"KMH","observedAt":"2025-01-01T00:00:01Z","accuracy":{"type":"Property","value":1E-7}},"huge":{"type":"Property","value":18446744073709551616},"street":{"type":"LanguageProperty","languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"type":"JsonProperty","json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":{"type":"Relationship","object":"urn:ngsi-ld:Person:1","datasetId":"urn:ngsi-ld:Dataset:o"},"location":{"type":"GeoProperty","value":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}}"#
    );
}

#[test]
fn golden_rich_entity_concise() {
    assert_eq!(
        written(ResponseMediaType::JsonLd, ResponseFormat::Concise),
        r#"{"@context":["https://example.org/ctx.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"],"id":"urn:ngsi-ld:Building:rich","type":"Building","speed":{"value":12.5,"unitCode":"KMH","observedAt":"2025-01-01T00:00:01Z","accuracy":1E-7},"huge":18446744073709551616,"street":{"languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":{"object":"urn:ngsi-ld:Person:1","datasetId":"urn:ngsi-ld:Dataset:o"},"location":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}"#
    );
}

#[test]
fn golden_rich_entity_key_values() {
    assert_eq!(
        written(ResponseMediaType::JsonLd, ResponseFormat::KeyValues),
        r#"{"@context":["https://example.org/ctx.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"],"id":"urn:ngsi-ld:Building:rich","type":"Building","speed":12.5,"huge":18446744073709551616,"street":{"languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":"urn:ngsi-ld:Person:1","location":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}"#
    );
}

#[test]
fn golden_rich_entity_as_geo_json() {
    assert_eq!(
        written(ResponseMediaType::GeoJson, ResponseFormat::Normalized),
        r#"{"@context":["https://example.org/ctx.jsonld","https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld"],"type":"Feature","geometry":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]},"id":"urn:ngsi-ld:Building:rich","properties":{"type":"Building","speed":{"type":"Property","value":12.5,"unitCode":"KMH","observedAt":"2025-01-01T00:00:01Z","accuracy":{"type":"Property","value":1E-7}},"huge":{"type":"Property","value":18446744073709551616},"street":{"type":"LanguageProperty","languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"type":"JsonProperty","json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":{"type":"Relationship","object":"urn:ngsi-ld:Person:1","datasetId":"urn:ngsi-ld:Dataset:o"},"location":{"type":"GeoProperty","value":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}}}"#
    );
}
