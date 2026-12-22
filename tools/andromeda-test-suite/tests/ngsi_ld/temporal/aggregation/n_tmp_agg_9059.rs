//! An open whole range period ends at the most recent instant the projection keeps.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    projected_rooms::Lists,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{
        NgsiLdMediaType,
        Property,
        evolution::{AggregationMethod, TemporalEntity},
    },
    query::temporal_query,
};

/// Pins: max without a period over a Room observing temperature until 10:00 and humidity until 12:00, asked after
/// 00:00, answers one temperature period from 00:00 to 10:00 under pick=id,type,temperature, as attrs=temperature does,
/// and to 12:00 without a list
/// Clause: 4.5.19.1, 5.7.3.5, 4.21, Table 6.19.3.1-1
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9059_an_open_whole_range_period_ends_at_the_last_instant_the_projection_keeps() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_id = namespace.urn("Room", 1)?;
    let evolution = TemporalEntity::builder()
        .id(room_id.clone())
        .entity_type(namespace.entity_type("Room")?)
        .property("temperature", Property::builder(21).observed_at("2026-11-06T08:00:00Z".parse()?))
        .property("temperature", Property::builder(23).observed_at("2026-11-06T10:00:00Z".parse()?))
        .property("humidity", Property::builder(40).observed_at("2026-11-06T12:00:00Z".parse()?))
        .build()?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let whole_range = || -> Result<_> { Ok(temporal_query::after("2026-11-06T00:00:00Z".parse()?).aggregation_methods([AggregationMethod::Max])) };
    let until = |end: &str| -> Result<_> {
        Ok(has_aggregate(
            "temperature",
            AggregationMethod::Max,
            all!(len(eq(1)), nth(0, period().value(23).start("2026-11-06T00:00:00Z".parse()?).end(end.parse()?))),
        ))
    };
    let picked = json
        .temporal()
        .retrieve_projected_aggregated(&room_id)
        .selection(whole_range()?)
        .maybe_pick(Lists::picking("id,type,temperature")?.pick)
        .send()
        .await?;
    expect_that!(picked.body(), until("2026-11-06T10:00:00Z")?);
    let named = json
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(whole_range()?)
        .attrs(vec!["temperature"])
        .send()
        .await?;
    expect_that!(named.body(), until("2026-11-06T10:00:00Z")?);
    let every = json.temporal().retrieve_aggregated(&room_id).selection(whole_range()?).send().await?;
    expect_that!(every.body(), until("2026-11-06T12:00:00Z")?);
    Ok(())
}
