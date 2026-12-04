//! An array holding a JSON null is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, RawJson},
};

/// Pins: Create Entity with a Property whose value is `[null]` answers 400 `BadRequestData` naming /tags/value/0,
/// and the Entity is not created: JSON-LD expansion drops the null, null cannot be used as a value in NGSI-LD, and a
/// null value is written as the JSON null literal `{"@type": "@json", "@value": null}`
/// Clause: 4.5.0, 5.2.1, 5.5.4
#[gtest]
#[tokio::test]
async fn n_ent_cre_9007_an_array_holding_a_json_null_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let empty_probe_id = namespace.urn("EmptyProbe", 1)?;
    let empty_probe_type = namespace.entity_type("EmptyProbe")?;
    let empty_probe = Entity::builder().id(empty_probe_id.clone()).entity_type(empty_probe_type).build()?;
    // The model refuses it (invalid value at tags), so `tags` is written as text.
    let tags: RawJson = r#"{"type": "Property", "value": [null]}"#.parse()?;
    let document = UncheckedDocument::from_entity(&empty_probe, Lossless::Normalized).set_member("tags", &tags);
    let request = broker.unchecked(&CreateEntity::builder().entity(&empty_probe).build())?.document(&document);
    let answer = broker.send_unchecked(request).await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/tags/value/0")
    );
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&empty_probe_id)
        .send()
        .await;
    expect_that!(&retrieved, answered(StatusCode::NOT_FOUND));
    Ok(())
}
