//! An aggregation period finer than a microsecond is refused.

use andromeda_test_suite::{broker, namespace::Namespace, outcome::Upserted, problem::problem};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        ErrorType,
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// Pins: Retrieve Temporal Evolution with sum and an `aggrPeriodDuration` of PT0.0000001S answers 400 `BadRequestData`
/// Clause: 4.5.19, 4.5.19.1, 6.3.20
/// Recorded: Andromeda bounds, not v1.9.1: a duration holds no part finer than a microsecond, the precision of a
/// `DateTime` (clause 4.6.3)
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9048_an_aggregation_period_finer_than_a_microsecond_is_refused() -> Result<()> {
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
    let refused = broker
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve_aggregated(&agg_id)
        .selection(
            temporal_query::between("2026-03-01T00:00:00Z".parse()?, "2026-03-01T01:00:00Z".parse()?)
                .aggregation_methods([AggregationMethod::Sum])
                .aggregation_period("PT0.0000001S".parse()?),
        )
        .send()
        .await;
    expect_that!(&refused, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    Ok(())
}
