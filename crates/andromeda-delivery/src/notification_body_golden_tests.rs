//! Pins the bytes a notification is written as, and the MQTT envelope that carries them.

use crate::{
    mqtt::envelope::build_envelope,
    notification_body::NotificationBody,
    notification_context::NotificationContext,
    request::{DeliveryRequest, NotificationDelivery},
};
use andromeda_json_literal::{JsonLiteral, raw_json::RawJson};
use andromeda_ngsi_ld_lexicon::identifier::Identifier;
use andromeda_ngsi_ld_model::{
    notification::{Notification, NotificationData},
    notification_media_type::NotificationMediaType,
};
use chrono::{TimeZone, Utc};
use pretty_assertions::assert_eq;
use std::str::FromStr;
use url::Url;

const DATA: &str = r#"[{"id":"urn:ngsi-ld:Building:1","type":"Building","speed":{"type":"Property","value":12.5,"accuracy":{"type":"Property","value":1E-7}},"huge":{"type":"Property","value":18446744073709551616},"street":{"type":"LanguageProperty","languageMap":{"fr":"Grand Place","@none":"Market"}},"config":{"type":"JsonProperty","json":{"z":[1,2,{"y":null}],"s":"é\n"}}}]"#;

fn written_notification(context: Option<&JsonLiteral>) -> NotificationBody {
    let id = Identifier::from_str("urn:ngsi-ld:Notification:1").expect("a notification id");
    let subscription = Identifier::from_str("urn:ngsi-ld:Subscription:1").expect("a subscription id");
    let notification = Notification::builder()
        .context(context)
        .id(&id)
        .subscription_id(&subscription)
        .notified_at(Utc.with_ymd_and_hms(2024, 6, 15, 12, 30, 0).single().expect("an instant"))
        .data(NotificationData::written(RawJson::validated(DATA.to_owned()).expect("written JSON")))
        .build();
    NotificationBody::written(&notification).expect("a written notification")
}

fn delivery(accept: &str, body: NotificationBody) -> DeliveryRequest {
    let endpoint = Url::parse("mqtt://broker:1883/topic").expect("an endpoint URI");
    let subscription = Identifier::from_str("urn:ngsi-ld:Subscription:1").expect("a subscription id");
    let context = NotificationContext::core();
    NotificationDelivery::builder()
        .endpoint_uri(&endpoint)
        .accept(Some(NotificationMediaType::from_str(accept).expect("a notification media type")))
        .receiver_info(None)
        .context(&context)
        .tenant(None)
        .subscription_id(&subscription)
        .build()
        .assemble(body)
}

#[test]
fn golden_notification_body_with_and_without_a_context() {
    let context = JsonLiteral::admit(r#"["https://example.org/ctx.jsonld"]"#).expect("a context");
    assert_eq!(
        [
            written_notification(Some(&context)).text().to_owned(),
            written_notification(None).text().to_owned()
        ],
        [
            format!(
                r#"{{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Notification:1","type":"Notification","subscriptionId":"urn:ngsi-ld:Subscription:1","notifiedAt":"2024-06-15T12:30:00Z","data":{DATA}}}"#
            ),
            format!(
                r#"{{"id":"urn:ngsi-ld:Notification:1","type":"Notification","subscriptionId":"urn:ngsi-ld:Subscription:1","notifiedAt":"2024-06-15T12:30:00Z","data":{DATA}}}"#
            ),
        ]
    );
}

#[test]
fn golden_mqtt_envelopes_of_a_notification() {
    let context = JsonLiteral::admit(r#"["https://example.org/ctx.jsonld"]"#).expect("a context");
    let envelope = |accept: &str, body: NotificationBody| String::from_utf8(build_envelope(&delivery(accept, body)).expect("an envelope")).expect("UTF-8");
    assert_eq!(
        [
            envelope("application/ld+json", written_notification(Some(&context))),
            envelope("application/json", written_notification(None)),
        ],
        [
            format!(
                r#"{{"metadata":{{"Content-Type":"application/ld+json"}},"body":{{"@context":["https://example.org/ctx.jsonld"],"id":"urn:ngsi-ld:Notification:1","type":"Notification","subscriptionId":"urn:ngsi-ld:Subscription:1","notifiedAt":"2024-06-15T12:30:00Z","data":{DATA}}}}}"#
            ),
            format!(
                r#"{{"metadata":{{"Content-Type":"application/json","Link":"<https://uri.etsi.org/ngsi-ld/v1/ngsi-ld-core-context-v1.9.jsonld>; rel=\"http://www.w3.org/ns/json-ld#context\"; type=\"application/ld+json\""}},"body":{{"id":"urn:ngsi-ld:Notification:1","type":"Notification","subscriptionId":"urn:ngsi-ld:Subscription:1","notifiedAt":"2024-06-15T12:30:00Z","data":{DATA}}}}}"#
            ),
        ]
    );
}
