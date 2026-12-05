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
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, RawJson, Value},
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
    let concise = Entity::builder().id(concise_id.clone()).entity_type(parcel_type.clone()).build()?;
    // The model holds `location` as a GeoProperty alone, so the member holding `@none` is written as text.
    let location: RawJson = r#"{"@none": {"type": "GeoProperty", "value": {"type": "Point", "coordinates": [1.5, 2.5]}}}"#.parse()?;
    let document = UncheckedDocument::from_entity(&concise, Lossless::Concise).set_member("location", &location);
    let request = broker.unchecked(&CreateEntity::builder().entity(&concise).build())?.document(&document);
    let answer = broker.send_unchecked(request).await;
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
