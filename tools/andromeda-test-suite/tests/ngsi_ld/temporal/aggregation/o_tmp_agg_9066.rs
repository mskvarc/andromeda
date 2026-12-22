//! A single number has no standard deviation.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    projected_rooms::hourly,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
};

/// Pins: over a Room with one humidity at 08:00 and temperatures of 5 at 08:00 and 10 and 20 at 09:00 and 09:30, Retrieve
/// and Query as `aggregatedValues` stddev and avg per hour answer an empty stddev beside one average for the humidity,
/// and for the temperature one stddev, 7.07 from 09:00 to 10:00, beside two averages
/// Clause: 4.5.0, 4.5.19, 4.5.19.1, 5.7.3.4, 5.7.4.4
/// Recorded: Table 4.5.19.1-1 does not say which standard deviation stddev is; Andromeda answers the sample deviation,
/// which a single number has none of
#[gtest]
#[tokio::test]
async fn o_tmp_agg_9066_a_single_number_has_no_standard_deviation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let room = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("humidity", Property::builder(40).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("temperature", Property::builder(5).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("temperature", Property::builder(10).observed_at("2026-11-06T09:00:00Z".parse()?))
        .property("temperature", Property::builder(20).observed_at("2026-11-06T09:30:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&room).send().await?.created()?;
    let methods = [AggregationMethod::Stddev, AggregationMethod::Avg];
    let (start, end) = ("2026-11-06T09:00:00Z".parse()?, "2026-11-06T10:00:00Z".parse()?);
    let deviating = || {
        all!(
            has_aggregate("humidity", AggregationMethod::Stddev, len(eq(0))),
            has_aggregate("humidity", AggregationMethod::Avg, len(eq(1))),
            has_aggregate(
                "temperature",
                AggregationMethod::Stddev,
                all!(len(eq(1)), nth(0, period().value_between(7.07, 7.08).start(start).end(end)))
            ),
            has_aggregate("temperature", AggregationMethod::Avg, len(eq(2)))
        )
    };
    let reading = broker.with_accept(Accept::any());
    let retrieved = reading
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Stddev)?.aggregation_methods(methods))
        .send()
        .await?;
    expect_that!(retrieved.body(), deviating());
    let queried = reading
        .temporal()
        .query_aggregated(hourly(AggregationMethod::Stddev)?.aggregation_methods(methods))
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(queried.items(), len(eq(1)));
    expect_that!(queried.items().first().or_fail()?, deviating());
    Ok(())
}
