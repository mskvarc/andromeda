//! A notification answers a JSON literal's strings, `previousJson` included, in one spelling, whatever escapes the
//! requests wrote.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    problem::answered,
    received_text::received_text,
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::NgsiLdMediaType,
    subscription::{ChangeReporting, Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use sonic_rs::pointer;

/// Pins: a Subscription with `showChanges` to an Entity whose `JsonProperty` `config` was created with `json` written
/// `{"\u00e9k": ["\u00e9\/x", "a\u0001b"]}`, notified of Replace Attribute writing `json` as `{"\u00e9k":
/// ["\u00e9\/y", "a\u0001c"]}`, carries `json` as the text `{"ék":["é/y","a\u0001c"]}` and `previousJson` as the
/// text `{"ék":["é/x","a\u0001b"]}`
/// Clause: 4.5.24.2, 4.6.4, 5.8.6
/// Recorded: a JSON literal spells its strings as IETF RFC 8785 section 3.2.2.2 does; clause 4.6.4 asks for the
/// content back and fixes no spelling of its escapes. The literal's object holds a single member, since IETF RFC 8259
/// section 4 leaves the members of an object unordered
#[gtest]
#[tokio::test]
async fn o_ntf_pay_9602_a_notification_answers_a_json_literal_s_strings_in_one_spelling() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let device_id = namespace.urn("Device", 1)?;
    let device_type = namespace.entity_type("Device")?;
    let subscription_id = namespace.subscription_id(1)?;
    let config = namespace.attribute("config")?;
    let created_json = r#"{"\u00e9k": ["\u00e9\/x", "a\u0001b"]}"#;
    let device = format!(r#"{{"id": "{device_id}", "type": "{device_type}", "{config}": {{"type": "JsonProperty", "json": {created_json}}}}}"#);
    let created = broker.send_unchecked(json_request_to(&broker, Method::POST, "entities", &device)?).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([device_type.as_str()])
        .watched_attributes([config.as_str()])
        .notification_triggers([NotificationTrigger::AttributeUpdated])
        .notification(
            NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?)
                .show_changes(ChangeReporting::WithPrevious)
                .build()?,
        )
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let replaced_json = r#"{"\u00e9k": ["\u00e9\/y", "a\u0001c"]}"#;
    let replaced = broker
        .send_unchecked(json_request_to(
            &broker,
            Method::PUT,
            &format!("entities/{device_id}/attrs/{config}"),
            &format!(r#"{{"type": "JsonProperty", "json": {replaced_json}}}"#),
        )?)
        .await;
    expect_that!(&replaced, answered(StatusCode::NO_CONTENT));
    sink.wait_for_at_least(1, 1).await?;
    let received = sink.received(1).await?;
    expect_that!(received, len(eq(1)));
    let body = &received.first().or_fail()?.body;
    expect_that!(
        received_text(body, &pointer!["data", 0, config.as_str(), "json"])?,
        eq(r#"{"ék":["é/y","a\u0001c"]}"#)
    );
    expect_that!(
        received_text(body, &pointer!["data", 0, config.as_str(), "previousJson"])?,
        eq(r#"{"ék":["é/x","a\u0001b"]}"#)
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    broker.entities().delete(&device_id).send().await?.done()?;
    Ok(())
}
