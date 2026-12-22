//! A retrieve reduces an aggregated evolution to the members its pick and omit keep.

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
    model::{AttributeName, NgsiLdMediaType, evolution::AggregationMethod},
};

/// Pins: Retrieve Temporal Evolution as `aggregatedValues` of a Room with temperature, humidity and name answers only
/// `id`, `type` and temperature under pick=id,type,temperature, only temperature under pick=temperature, every member
/// but humidity under omit=humidity, every member but humidity and `type` under omit=type,humidity, and `id`, `type`
/// and temperature under pick=id,type,temperature beside omit=humidity, the temperature aggregated as attrs=temperature
/// answers it
/// Clause: 5.7.3.5, 4.21, 4.5.19, Table 6.19.3.1-1
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9051_a_retrieve_reduces_an_aggregated_evolution_to_its_projection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let temperature = "temperature".parse::<AttributeName>()?;
    let room_id = namespace.urn("Room", 1)?;
    let evolution = room(&room_id, &namespace.entity_type("Room")?, 21, 40)?;
    broker.temporal().create_or_update(&evolution).send().await?.created()?;
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let named = json
        .temporal()
        .retrieve_aggregated(&room_id)
        .selection(hourly(AggregationMethod::Max)?)
        .attrs(vec!["temperature"])
        .send()
        .await?;
    expect_that!(
        named.body(),
        has_aggregate(
            "temperature",
            AggregationMethod::Max,
            all!(
                len(eq(1)),
                nth(
                    0,
                    period().value(21).start("2026-11-06T08:00:00Z".parse()?).end("2026-11-06T09:00:00Z".parse()?)
                )
            )
        )
    );
    for (lists, kept) in [
        (Lists::picking("id,type,temperature")?, vec!["id", "type", "temperature"]),
        (Lists::picking("temperature")?, vec!["temperature"]),
        (Lists::omitting("humidity")?, vec!["id", "type", "name", "temperature"]),
        (Lists::omitting("type,humidity")?, vec!["id", "name", "temperature"]),
        (Lists::picking("id,type,temperature")?.but("humidity")?, vec!["id", "type", "temperature"]),
    ] {
        let retrieved = json
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::Max)?)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .send()
            .await?;
        let reduced = retrieved.body();
        expect_that!(members(reduced), eq(&kept), "under {lists:?}");
        expect_that!(
            reduced.attributes.get(&temperature),
            eq(named.body().attributes.get(&temperature)),
            "under {lists:?}"
        );
    }
    Ok(())
}
