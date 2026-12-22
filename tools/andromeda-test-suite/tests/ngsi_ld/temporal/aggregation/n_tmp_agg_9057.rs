//! A q reads an attribute the projection of an aggregated query leaves out.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, evolution::AggregationMethod},
    query::q,
};

/// Pins: Query Temporal Evolution of Entities as `aggregatedValues` with q=humidity>30 and pick=id,type,temperature
/// answers only the Room whose humidity is 40, with `id`, `type` and temperature, and not the one whose humidity is 10
/// Clause: 5.7.4.4, 5.7.4.5, 4.21, 4.5.19
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9057_a_q_reads_an_attribute_the_projection_leaves_out() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room_type = namespace.entity_type("Room")?;
    let humid_id = namespace.urn("Room", 1)?;
    for (id, temperature, humidity) in [(humid_id.clone(), 21, 40), (namespace.urn("Room", 2)?, 25, 10)] {
        let evolution = room(&id, &room_type, temperature, humidity)?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Max)?)
        .entity_type(&room_type)
        .q(q::attr("humidity").gt(30))
        .maybe_pick(Lists::picking("id,type,temperature")?.pick)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(1)));
    let reduced = page.items().first().or_fail()?;
    expect_that!(reduced.id.as_ref(), some(eq(&humid_id)));
    expect_that!(members(reduced), elements_are![eq(&"id"), eq(&"type"), eq(&"temperature")]);
    expect_that!(reduced, has_aggregate("temperature", AggregationMethod::Max, nth(0, period().value(21))));
    Ok(())
}
