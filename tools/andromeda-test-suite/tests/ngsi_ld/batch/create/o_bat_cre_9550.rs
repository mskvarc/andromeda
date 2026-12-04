//! A batch entity holding a key spelled as a keyword JSON-LD expansion drops is a per-entity bad request data.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    nth::nth,
    partial_outcome::PartialSuccess,
    problem::answered,
    report_matcher::batch_error,
    value::object,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, ErrorType, NgsiLdMediaType, Value},
};

/// Pins: Batch Entity Creation of a Shop whose Property p is `{"@none": 1, "b": 2}` beside a Shop whose Property p is
/// `{"b": 2}` answers 207 with the first in errors as `BadRequestData` and the second in success; the first is not
/// created and the second holds its p
/// Clause: 4.6.4, 5.5.4, 5.6.7.4
/// Recorded: 4.6.4 asks for a value back as written and JSON-LD 1.1 expansion drops `@none` from a node object;
/// Andromeda refuses such an entity with `BadRequestData` on its own and creates the entities beside it
#[gtest]
#[tokio::test]
async fn o_bat_cre_9550_an_entity_holding_a_dropped_keyword_is_a_per_entity_bad_request_data() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let shop_type = namespace.entity_type("Shop")?;
    let refused_id = namespace.urn("Shop", "refused")?;
    let created_id = namespace.urn("Shop", "created")?;
    let kept = object([("b", Value::from(2))]);
    let entities = [
        Entity::builder()
            .id(refused_id.clone())
            .entity_type(shop_type.clone())
            .property("p", object([("@none", Value::from(1)), ("b", Value::from(2))]))
            .build()?,
        Entity::builder()
            .id(created_id.clone())
            .entity_type(shop_type)
            .property("p", kept.clone())
            .build()?,
    ];
    let report = broker.entities().batch_create(&entities).send().await?.partial()?;
    expect_that!(&report.errors, len(eq(1)));
    expect_that!(&report.errors, nth(0, batch_error().entity(&refused_id).problem(ErrorType::BadRequestData)));
    expect_that!(&report.success, len(eq(1)));
    expect_that!(&report.success, nth(0, eq(&created_id)));
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let refused = json.with_responses().entities().retrieve(&refused_id).send().await;
    expect_that!(&refused, answered(StatusCode::NOT_FOUND));
    let created = json.entities().retrieve(&created_id).send().await?;
    expect_that!(created.body(), has_attribute("p", property().value(kept)));
    Ok(())
}
