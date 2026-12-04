//! A merge holding a key spelled as a keyword JSON-LD expansion drops is bad request data and leaves the value.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, ErrorType, NgsiLdMediaType, Value},
};

/// Pins: Merge Entity with a fragment setting the Property p to `{"@none": 1, "b": 2}` over a held p of `{"a": 1}`
/// answers 400 `BadRequestData` naming /p/value/@none, and Retrieve Entity answers p unchanged
/// Clause: 4.6.4, 5.5.4, 5.6.17.4
/// Recorded: 4.6.4 asks for a value back as written and JSON-LD 1.1 expansion drops `@none` from a node object, so a
/// merge would leave out the member it carries; Andromeda refuses it with `BadRequestData` naming where it stands, as
/// on every write
#[gtest]
#[tokio::test]
async fn o_ent_mrg_9550_a_merge_holding_a_dropped_keyword_is_bad_request_data_and_leaves_the_value() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_id = namespace.urn("Shop", "merged")?;
    let held = object([("a", Value::from(1))]);
    let shop = Entity::builder()
        .id(shop_id.clone())
        .entity_type(namespace.entity_type("Shop")?)
        .property("p", held.clone())
        .build()?;
    broker.entities().create(&shop).send().await?.done()?;
    let fragment = EntityFragment::builder()
        .property("p", object([("@none", Value::from(1)), ("b", Value::from(2))]))
        .build()?;
    let answer = broker.with_responses().entities().merge(&shop_id, &fragment).send().await;
    expect_that!(
        &answer,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail_containing("/p/value/@none")
    );
    let retrieved = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&shop_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("p", property().value(held)));
    Ok(())
}
