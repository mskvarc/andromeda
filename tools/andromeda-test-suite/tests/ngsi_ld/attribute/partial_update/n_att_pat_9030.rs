//! A partial update to a json of numbers is bad request data and leaves the held json.

use andromeda_test_suite::{
    attribute_matcher::attribute_of,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeKind, Entity, ErrorType, JsonProperty, NgsiLdMediaType, RawJson},
};
use serde_json::json;

/// Pins: Partial Attribute Update of a held `JsonProperty` with a fragment whose `json` is `[1, 2]` answers 400
/// `BadRequestData`, and Retrieve Entity answers the held `json` unchanged: clause 4.5.24.2 makes `json` "a raw JSON
/// object (or array of objects)"
/// Clause: 4.5.24.2, 5.5.4, 5.6.4.4
#[gtest]
#[tokio::test]
async fn n_att_pat_9030_a_partial_update_to_a_json_of_numbers_is_bad_request_data_and_leaves_the_held_json() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("JsonShapeProbe", "partial-update")?;
    let probe = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("JsonShapeProbe")?)
        .json_property("tickets", JsonProperty::builder(r#"{"a": 1}"#.parse::<RawJson>()?))
        .build()?;
    broker.entities().create(&probe).send().await?.done()?;
    // The fragment is sent as written so that its `json` reaches the broker exactly as the case states it.
    let request = json_request_to(
        &broker,
        Method::PATCH,
        &format!("entities/{id}/attrs/tickets"),
        r#"{"type": "JsonProperty", "json": [1, 2]}"#,
    )?;
    let answer = broker.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
    expect_that!(
        retrieved.body(),
        has_attribute("tickets", attribute_of(AttributeKind::JsonProperty).json(json!({"a": 1})))
    );
    Ok(())
}
