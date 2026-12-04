//! A typeless json array is a json property in either representation.

use andromeda_test_suite::{body_json::json_equals, broker, namespace::Namespace, problem::answered};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        UncheckedDocument,
        headers::Accept,
        operation::{CreateEntity, RepresentationSpelling, RetrieveEntity},
    },
    model::{Entity, Lossless, NgsiLdMediaType, RawJson},
};
use serde_json::json;

/// Pins: Create Entity with `"tickets": {"json": [{"code": "a"}, {"code": "b"}]}` and `"none": {"json": []}`, both
/// without `type`, answers 201, and Retrieve Entity answers each as a `JsonProperty` holding its array as written:
/// `{"type": "JsonProperty", "json": <array>}` in the normalized representation and `{"json": <array>}` in the concise
/// one. Clause 4.5.24.3 infers `JsonProperty` from `json`, clause 5.2.38 and Table 5.2.38-1 name the omitted `type` as
/// the concise representation's only difference, and clause 4.5.2.1 makes the two representations equally valid and
/// lossless, so the concise `json` holds what the normalized one does
/// Clause: 4.5.24.2, 4.5.24.3, 5.2.38, 4.5.2.1
#[gtest]
#[tokio::test]
async fn n_ent_cre_9073_a_typeless_json_array_is_a_json_property_in_either_representation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let id = namespace.urn("JsonShapeProbe", "typeless")?;
    let probe = Entity::builder().id(id.clone()).entity_type(namespace.entity_type("JsonShapeProbe")?).build()?;
    // The model writes every JsonProperty with its `type`, so the typeless members are written as text.
    let tickets: RawJson = r#"{"json": [{"code": "a"}, {"code": "b"}]}"#.parse()?;
    let none: RawJson = r#"{"json": []}"#.parse()?;
    let document = UncheckedDocument::from_entity(&probe, Lossless::Normalized)
        .set_member("tickets", &tickets)
        .set_member("none", &none);
    let request = broker.unchecked(&CreateEntity::builder().entity(&probe).build())?.document(&document);
    expect_that!(&broker.send_unchecked(request).await, answered(StatusCode::CREATED));
    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let tickets_json = json!([{"code": "a"}, {"code": "b"}]);
    // Each representation is read as received: the concise one is pinned by the members it leaves out.
    let normalized = reader
        .send_unchecked(reader.unchecked(&RetrieveEntity::builder().id(&id).format(Lossless::Normalized).build())?)
        .await?;
    expect_that!(
        normalized.body(),
        json_equals("$.tickets", json!({"type": "JsonProperty", "json": tickets_json.clone()}))
    );
    expect_that!(normalized.body(), json_equals("$.none", json!({"type": "JsonProperty", "json": []})));
    let concise = reader
        .send_unchecked(
            reader.unchecked(
                &RetrieveEntity::builder()
                    .id(&id)
                    .format(Lossless::Concise)
                    .spelling(RepresentationSpelling::default().in_options())
                    .build(),
            )?,
        )
        .await?;
    expect_that!(concise.body(), json_equals("$.tickets", json!({"json": tickets_json})));
    expect_that!(concise.body(), json_equals("$.none", json!({"json": []})));
    Ok(())
}
