//! An aggregation period with a decimal comma lays half-hour periods.

use andromeda_test_suite::{
    aggregated_answer,
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{QueryParameter, headers::Accept, operation::TemporalSelection},
    model::{
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// Pins: Retrieve Temporal Evolution with sum, `aggrPeriodDuration` PT0,5H and `timerel` between 00:00 and 01:00 over
/// instances of 1, 2 and 4 at 00:10, 00:20 and 00:40 answers two periods, 00:00 to 00:30 with 3 and 00:30 to 01:00
/// with 4
/// Clause: 4.5.19, 4.5.19.1, 6.3.20
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9049_an_aggregation_period_with_a_decimal_comma_lays_half_hour_periods() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let agg_id = namespace.urn("Agg", 1)?;
    let agg_type = namespace.entity_type("Agg")?;
    let agg_evolution = TemporalEntity::builder()
        .id(agg_id.clone())
        .entity_type(agg_type)
        .property("speed", Property::builder(1).observed_at("2026-03-01T00:10:00Z".parse()?))
        .property("speed", Property::builder(2).observed_at("2026-03-01T00:20:00Z".parse()?))
        .property("speed", Property::builder(4).observed_at("2026-03-01T00:40:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&agg_evolution).send().await?.created()?;
    let window = temporal_query::between("2026-03-01T00:00:00Z".parse()?, "2026-03-01T01:00:00Z".parse()?)
        .aggregation_methods([AggregationMethod::Sum])
        .aggregation_period("PT30M".parse()?)
        .build()?;
    let operation = aggregated_answer::retrieval(&agg_id, TemporalSelection::Query(&window), &[]);
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    // The model writes a decimal comma as a full stop, so `aggrPeriodDuration` is written as text.
    let request = json.unchecked(&operation)?.query_parameter(QueryParameter::AggrPeriodDuration, "PT0,5H")?;
    let aggregated = aggregated_answer::read(&json.send_unchecked(request).await?)?;
    expect_that!(
        &aggregated,
        has_aggregate(
            "speed",
            AggregationMethod::Sum,
            all!(
                len(eq(2)),
                nth(0, period().value(3).start("2026-03-01T00:00:00Z".parse()?).end("2026-03-01T00:30:00Z".parse()?)),
                nth(1, period().value(4).start("2026-03-01T00:30:00Z".parse()?).end("2026-03-01T01:00:00Z".parse()?))
            )
        )
    );
    Ok(())
}
