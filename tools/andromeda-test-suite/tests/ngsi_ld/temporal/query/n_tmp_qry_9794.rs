//! A q with alternatives over two Attributes is answered over a long history.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::{q, temporal_query},
};

/// How many speeds the history holds, one a second.
const SPEEDS: u32 = 24_000;

/// Pins: over a Vehicle with 24,000 speeds, one a second, and one brand, Query Temporal Evolution of Entities with
/// q speed==1|brand=="x" and `aggregatedValues` is answered before the client gives up, and counts the one speed and
/// the brand
/// Clause: 5.7.4.4, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_tmp_qry_9794_alternatives_over_two_attributes_are_answered_over_a_long_history() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let start = TemporalEntity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .property("brand", Property::builder("y").observed_at("2026-11-06T00:00:00Z".parse()?));
    let history = (0..SPEEDS)
        .try_fold(start, |history, second| -> Result<_> {
            let observed_at = format!("2026-11-06T{:02}:{:02}:{:02}Z", second / 3_600, second / 60 % 60, second % 60);
            Ok(history.property("speed", Property::builder(i64::from(second)).observed_at(observed_at.parse()?)))
        })?
        .build()?;
    broker.temporal().create_or_update(&history).send().await?.created()?;

    let since = temporal_query::after("2026-11-06T00:00:00Z".parse()?);
    let counted = broker
        .temporal()
        .query_aggregated(since.aggregation_methods([AggregationMethod::TotalCount]))
        .entity_type(&vehicle_type)
        .q(q::attr("speed").eq(1).or(q::attr("brand").eq("x")))
        .send()
        .await?;
    verify_that!(
        counted.items(),
        elements_are![all!(
            has_aggregate("speed", AggregationMethod::TotalCount, nth(0, period().value(1))),
            has_aggregate("brand", AggregationMethod::TotalCount, nth(0, period().value(1)))
        )]
    )
}
