//! A typeless json array fragment replaces the held json.

use andromeda_test_suite::{
    attribute_matcher::attribute_of,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::answered,
    written_json::json_request_to,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    model::{AttributeKind, Entity, JsonProperty, NgsiLdMediaType, RawJson},
};
use serde_json::json;

/// Pins: Partial Attribute Update of a held `JsonProperty` with the fragment `{"json": [{"code": "c"}]}`, which carries
/// no `type`, answers 204, and Retrieve Entity answers the `JsonProperty` holding `[{"code": "c"}]`: clause 4.5.24.3
/// infers `JsonProperty` from `json`, and clause 5.2.38 and Table 5.2.38-1 put no other bound on the concise `json`
/// than on the normalized one, "a raw JSON object (or array of objects)" (clause 4.5.24.2)
/// Clause: 4.5.24.2, 4.5.24.3, 5.2.38, 5.6.4.4
#[gtest]
#[tokio::test]
async fn n_att_pat_9031_a_typeless_json_array_fragment_replaces_the_held_json() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("JsonShapeProbe", "typeless-update")?;
    let probe = Entity::builder()
        .id(id.clone())
        .entity_type(namespace.entity_type("JsonShapeProbe")?)
        .json_property("tickets", JsonProperty::builder(r#"[{"code": "a"}]"#.parse::<RawJson>()?))
        .build()?;
    broker.entities().create(&probe).send().await?.done()?;
    // The model writes every JsonProperty with its `type`, so the typeless fragment is sent as written.
    let request = json_request_to(&broker, Method::PATCH, &format!("entities/{id}/attrs/tickets"), r#"{"json": [{"code": "c"}]}"#)?;
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::NO_CONTENT));
    let retrieved = broker.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
    expect_that!(
        retrieved.body(),
        has_attribute("tickets", attribute_of(AttributeKind::JsonProperty).json(json!([{"code": "c"}])))
    );
    Ok(())
}
