//! An entity map lifetime outside ISO 8601 is refused.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Done, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        QueryParameter,
        headers::Accept,
        operation::{EntityMapRequest, QueryEntities},
    },
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType},
    query::builders::SelectorTypeBuilder,
};

/// Pins: Query Entities with `entityMap` true and an `entityMapLifetime` of P1DT, a time designator with no time
/// element after it, answers 400 `BadRequestData`
/// Clause: Table 6.4.3.2-1, 4.5.19.1, 6.3.19
#[gtest]
#[tokio::test]
async fn n_map_qen_9024_an_entity_map_lifetime_outside_iso_8601_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .property("speed", 50)
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let vehicles = SelectorTypeBuilder::from(&vehicle_type).build()?;
    let map = EntityMapRequest::returned_for("PT1H".parse()?);
    let query = QueryEntities::builder()
        .entity_type(&vehicles)
        .entity_map(&map)
        .format(Lossless::Normalized)
        .build();
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    // The model refuses it (no time element after the time designator), so `entityMapLifetime` is written as text.
    let request = json.unchecked(&query)?.query_parameter(QueryParameter::EntityMapLifetime, "P1DT")?;
    expect_that!(&json.send_unchecked(request).await, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    Ok(())
}
