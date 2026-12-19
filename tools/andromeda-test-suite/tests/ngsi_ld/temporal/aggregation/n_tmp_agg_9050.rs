//! An aggregation period with a fraction before the last element is refused.

use andromeda_test_suite::{aggregated_answer, broker, namespace::Namespace, outcome::Upserted, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{QueryParameter, headers::Accept, operation::TemporalSelection},
    model::{ErrorType, NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query::AggregationMethods,
};

/// Pins: Retrieve Temporal Evolution with sum and an `aggrPeriodDuration` of P1.5DT2H, a fraction on the days ahead of
/// the hours, answers 400 `BadRequestData`
/// Clause: 4.5.19, 4.5.19.1, 6.3.20
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9050_an_aggregation_period_with_a_fraction_before_the_last_element_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let agg_id = namespace.urn("Agg", 1)?;
    let agg_type = namespace.entity_type("Agg")?;
    let agg_evolution = TemporalEntity::builder()
        .id(agg_id.clone())
        .entity_type(agg_type)
        .property("speed", Property::builder(1).observed_at("2026-03-01T00:10:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&agg_evolution).send().await?.created()?;
    let range = aggregated_answer::unbounded("sum".parse::<AggregationMethods>()?);
    let operation = aggregated_answer::retrieval(&agg_id, TemporalSelection::Default(&range), &[]);
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    // The model refuses it (a fraction before the last element), so `aggrPeriodDuration` is written as text.
    let request = json.unchecked(&operation)?.query_parameter(QueryParameter::AggrPeriodDuration, "P1.5DT2H")?;
    expect_that!(&json.send_unchecked(request).await, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    Ok(())
}
