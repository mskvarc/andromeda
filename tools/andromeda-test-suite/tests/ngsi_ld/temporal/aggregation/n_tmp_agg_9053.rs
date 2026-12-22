//! A query reduces every aggregated evolution to the members its pick and omit keep, by GET and by POST.

use andromeda_test_suite::{
    broker,
    namespace::Namespace,
    outcome::Upserted,
    projected_rooms::{Lists, hourly, members, room},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{AttributeName, NgsiLdMediaType, evolution::AggregationMethod},
};

/// Pins: Query Temporal Evolution of Entities as `aggregatedValues` over two Rooms with temperature, humidity and name,
/// sent by GET and by POST, answers both Rooms with only `id`, `type` and temperature under pick=id,type,temperature,
/// only temperature under pick=temperature, every member but humidity under omit=humidity, and every member but humidity
/// and `type` under omit=type,humidity, the temperature aggregated as attrs=temperature answers it
/// Clause: 5.7.4.5, 4.21, 4.5.19, Table 6.18.3.2-1, 6.24.3.1
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9053_a_query_reduces_every_aggregated_evolution_to_its_projection() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let temperature = "temperature".parse::<AttributeName>()?;
    let room_type = namespace.entity_type("Room")?;
    for (suffix, temperature) in [(1, 21), (2, 25)] {
        let evolution = room(&namespace.urn("Room", suffix)?, &room_type, temperature, 40)?;
        broker.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let json = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for method in [QueryMethod::Get, QueryMethod::Post] {
        let named = json
            .temporal()
            .query_aggregated(hourly(AggregationMethod::Max)?)
            .entity_type(&room_type)
            .attrs(vec!["temperature"])
            .method(method)
            .send()
            .await?;
        expect_that!(named.items(), len(eq(2)));
        for (lists, kept) in [
            (Lists::picking("id,type,temperature")?, vec!["id", "type", "temperature"]),
            (Lists::picking("temperature")?, vec!["temperature"]),
            (Lists::omitting("humidity")?, vec!["id", "type", "name", "temperature"]),
            (Lists::omitting("type,humidity")?, vec!["id", "name", "temperature"]),
        ] {
            let page = json
                .temporal()
                .query_projected_aggregated(hourly(AggregationMethod::Max)?)
                .entity_type(&room_type)
                .maybe_pick(lists.pick.clone())
                .maybe_omit(lists.omit.clone())
                .method(method)
                .send()
                .await?;
            expect_that!(page.items(), len(eq(2)), "under {lists:?} by {method:?}");
            for (reduced, whole) in page.items().iter().zip(named.items()) {
                expect_that!(members(reduced), eq(&kept), "under {lists:?} by {method:?}");
                expect_that!(
                    reduced.attributes.get(&temperature),
                    eq(whole.attributes.get(&temperature)),
                    "under {lists:?} by {method:?}"
                );
            }
        }
    }
    Ok(())
}
