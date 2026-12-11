//! Pins the bytes a notification's `data` member is written as for the rich entity.

use crate::{
    entity_response_golden_tests::rich_entity,
    geometry_selection::GeometrySelection,
    notification_data::{DataShape, notification_data},
    notification_entity::{NotificationEntity, StampedInstants},
};
use andromeda_http_headers::media_type::ResponseMediaType;
use andromeda_json_literal::JsonLiteral;
use andromeda_ngsi_ld_representation::response_format::ResponseFormat;
use chrono::{TimeZone, Utc};
use pretty_assertions::assert_eq;

fn data(media_type: ResponseMediaType, format: ResponseFormat, context: Option<&JsonLiteral>) -> String {
    let entity = rich_entity();
    let stamped = StampedInstants {
        created_at: Utc.with_ymd_and_hms(2025, 1, 1, 0, 0, 0).single(),
        modified_at: Utc.with_ymd_and_hms(2025, 1, 2, 10, 11, 12).single(),
        expires_at: None,
        deleted_at: None,
    };
    let notified = [NotificationEntity::new(&entity, &stamped, format)];
    let shape = DataShape {
        media_type,
        selection: GeometrySelection::new(None, &[]),
        context,
    };
    notification_data(&notified, shape).expect("the data is written").text().to_owned()
}

#[test]
fn golden_notification_data_of_the_rich_entity() {
    let context = JsonLiteral::admit(r#"["https://example.org/ctx.jsonld"]"#).expect("a context");
    assert_eq!(
        [
            data(ResponseMediaType::JsonLd, ResponseFormat::Normalized, Some(&context)),
            data(ResponseMediaType::Json, ResponseFormat::Concise, None),
            data(ResponseMediaType::Json, ResponseFormat::KeyValues, None),
            data(ResponseMediaType::GeoJson, ResponseFormat::Normalized, Some(&context)),
        ],
        [
            r#"[{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Building:rich","type":"Building","createdAt":"2025-01-01T00:00:00Z","modifiedAt":"2025-01-02T10:11:12Z","speed":{"type":"Property","value":12.5,"unitCode":"KMH","observedAt":"2025-01-01T00:00:01Z","accuracy":{"type":"Property","value":1E-7}},"huge":{"type":"Property","value":18446744073709551616},"street":{"type":"LanguageProperty","languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"type":"JsonProperty","json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":{"type":"Relationship","object":"urn:ngsi-ld:Person:1","datasetId":"urn:ngsi-ld:Dataset:o"},"location":{"type":"GeoProperty","value":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}}]"#,
            r#"[{"id":"urn:ngsi-ld:Building:rich","type":"Building","createdAt":"2025-01-01T00:00:00Z","modifiedAt":"2025-01-02T10:11:12Z","speed":{"value":12.5,"unitCode":"KMH","observedAt":"2025-01-01T00:00:01Z","accuracy":1E-7},"huge":18446744073709551616,"street":{"languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":{"object":"urn:ngsi-ld:Person:1","datasetId":"urn:ngsi-ld:Dataset:o"},"location":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}]"#,
            r#"[{"id":"urn:ngsi-ld:Building:rich","type":"Building","createdAt":"2025-01-01T00:00:00Z","modifiedAt":"2025-01-02T10:11:12Z","speed":12.5,"huge":18446744073709551616,"street":{"languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":"urn:ngsi-ld:Person:1","location":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}]"#,
            r#"{"@context":["https://example.org/ctx.jsonld"],"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]},"id":"urn:ngsi-ld:Building:rich","properties":{"type":"Building","createdAt":"2025-01-01T00:00:00Z","modifiedAt":"2025-01-02T10:11:12Z","speed":{"type":"Property","value":12.5,"unitCode":"KMH","observedAt":"2025-01-01T00:00:01Z","accuracy":{"type":"Property","value":1E-7}},"huge":{"type":"Property","value":18446744073709551616},"street":{"type":"LanguageProperty","languageMap":{"fr":"Grand Place","nl":"Grote Markt","@none":"Market"}},"config":{"type":"JsonProperty","json":{"z":[1,2,{"y":null}],"a":{"b":{"c":true}},"s":"é\n"}},"owner":{"type":"Relationship","object":"urn:ngsi-ld:Person:1","datasetId":"urn:ngsi-ld:Dataset:o"},"location":{"type":"GeoProperty","value":{"type":"Polygon","coordinates":[[[0,0],[2.5,0],[2.5,2.5],[0,0]]]}}}}]}"#,
        ]
    );
}
