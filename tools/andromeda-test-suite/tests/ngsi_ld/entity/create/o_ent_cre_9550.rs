//! A value holding a key spelled `@none` is bad request data.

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
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, Value},
};

/// Pins: Create Entity in the concise representation with the attribute location written as
/// `{"@none": {"type": "GeoProperty", "value": <Point>}}`, a concise Property whose value holds the key `@none`,
/// answers 400 `BadRequestData` naming /location/value/@none, and with the normalized Property p whose value is
/// `{"@none": {"name": "x"}, "label": "y"}` answers 400 `BadRequestData` naming /p/value/@none; neither Entity is
/// created
/// Clause: 4.5.2.3, 4.6.4, 5.5.4
/// Recorded: 4.6.4 asks for a value back as written and JSON-LD 1.1 expansion drops `@none` from a node object, so the
/// member and everything under it would vanish; Andromeda refuses such a key with `BadRequestData` naming where it
/// stands rather than store a value without it
#[gtest]
#[tokio::test]
async fn o_ent_cre_9550_a_value_holding_a_key_spelled_none_is_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let parcel_type = namespace.entity_type("Parcel")?;
    let concise_id = namespace.urn("Parcel", "concise")?;
    let point = object([
        ("type", Value::from("Point")),
        ("coordinates", Value::Array(vec![Value::Number("1.5".parse()?), Value::Number("2.5".parse()?)])),
    ]);
    let concise = Entity::builder()
        .id(concise_id.clone())
        .entity_type(parcel_type.clone())
        .property(
            "location",
            object([("@none", object([("type", Value::from("GeoProperty")), ("value", point)]))]),
        )
        .build()?;
    let answer = broker.with_responses().entities().create(&concise).form(Lossless::Concise).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/location/value/@none")
    );
    let normalized_id = namespace.urn("Parcel", "normalized")?;
    let normalized = Entity::builder()
        .id(normalized_id.clone())
        .entity_type(parcel_type)
        .property("p", object([("@none", object([("name", Value::from("x"))])), ("label", Value::from("y"))]))
        .build()?;
    let answer_2 = broker.with_responses().entities().create(&normalized).send().await;
    expect_that!(
        &answer_2,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/@none")
    );
    let json = broker.with_responses().with_accept(Accept::new(NgsiLdMediaType::Json));
    for id in [&concise_id, &normalized_id] {
        let retrieved = json.entities().retrieve(id).send().await;
        expect_that!(&retrieved, answered(StatusCode::NOT_FOUND), "{id}");
    }
    Ok(())
}
