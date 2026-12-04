//! A temporal instance holding a key spelled as a keyword JSON-LD expansion drops is bad request data.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    problem::{answered, problem},
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{ErrorType, NgsiLdMediaType, Property, Value, evolution::TemporalEntity},
};

/// Pins: Create or Update Temporal Evolution whose Property p holds an instance with the value `{"@none": 1, "b": 2}`
/// answers 400 `BadRequestData` naming /p/0/value/@none, and creates nothing
/// Clause: 4.6.4, 5.5.4, 5.6.11.4
/// Recorded: 4.6.4 asks for a value back as written and JSON-LD 1.1 expansion drops `@none` from a node object;
/// Andromeda refuses such an instance with `BadRequestData` naming where the key stands, as on every write
#[gtest]
#[tokio::test]
async fn o_tmp_ups_9550_a_temporal_instance_holding_a_dropped_keyword_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "temporal")?;
    let evolution = TemporalEntity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property(
            "p",
            Property::builder(object([("@none", Value::from(1)), ("b", Value::from(2))])).observed_at("2024-01-01T00:00:00Z".parse()?),
        )
        .build()?;
    let answer = broker.with_responses().temporal().create_or_update(&evolution).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/0/value/@none")
    );
    let retrieved = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&shop_id)
        .send()
        .await;
    expect_that!(&retrieved, answered(StatusCode::NOT_FOUND));
    Ok(())
}
