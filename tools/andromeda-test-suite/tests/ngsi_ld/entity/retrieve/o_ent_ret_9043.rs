//! A JSON literal's strings are answered in one spelling, whatever escapes the request wrote.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, problem::answered, received_text::received_text, written_json::json_request_to};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::operation::{RepresentationSpelling, RetrieveEntity},
    model::Lossless,
};
use sonic_rs::pointer;

/// Pins: Create Entity with the `JsonProperty` `config` whose `json` is written `{"\u00e9k": ["\u00e9\/x",
/// "a\u0001b"]}` is answered by Retrieve Entity, normalized and concise, with the `json` text
/// `{"ék":["é/x","a\u0001b"]}`, in which only the control character keeps an escape
/// Clause: 4.5.24.2, 4.6.4, 5.7.1
/// Recorded: a JSON literal spells its strings as IETF RFC 8785 section 3.2.2.2 does; clause 4.6.4 asks for the
/// content back and fixes no spelling of its escapes. The literal's object holds a single member, since IETF RFC 8259
/// section 4 leaves the members of an object unordered
#[gtest]
#[tokio::test]
async fn o_ent_ret_9043_a_json_literal_s_strings_are_answered_in_one_spelling() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let device_id = namespace.urn("Device", 1)?;
    let device_type = namespace.entity_type("Device")?;
    let config = namespace.attribute("config")?;
    let written = r#"{"\u00e9k": ["\u00e9\/x", "a\u0001b"]}"#;
    let device = format!(r#"{{"id": "{device_id}", "type": "{device_type}", "{config}": {{"type": "JsonProperty", "json": {written}}}}}"#);
    let created = broker.send_unchecked(json_request_to(&broker, Method::POST, "entities", &device)?).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let spelling = RepresentationSpelling::default().in_options();
    for request in [
        broker.unchecked(&RetrieveEntity::builder().id(&device_id).format(Lossless::Normalized).build())?,
        broker.unchecked(&RetrieveEntity::builder().id(&device_id).format(Lossless::Concise).spelling(spelling).build())?,
    ] {
        let body = broker.send_unchecked(request).await?.into_body();
        expect_that!(received_text(&body, &pointer![config.as_str(), "json"])?, eq(r#"{"ék":["é/x","a\u0001b"]}"#));
    }
    broker.entities().delete(&device_id).send().await?.done()?;
    Ok(())
}
