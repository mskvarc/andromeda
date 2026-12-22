//! A request following an Entity Map aggregates the same parts as the request that created it.

use andromeda_test_suite::{
    aggregation_matcher::{has_aggregate, period},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    nth::nth,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, hourly},
    shared_averages::{mixing_units, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::EntityMapRequest},
    model::{
        Projected,
        evolution::{AggregatedTemporalEntity, AggregationMethod},
    },
};

/// Pins: with a registration whose `cooldown` is an hour, Query Temporal Evolution of Entities as `aggregatedValues` avg
/// with pick=id,type,temperature that asks for an Entity Map, and the same query sent twice more with the
/// `NGSILD-EntityMap` it answered, each answer the temperature average 24 of a Room brokers A and B hold and 21 of one
/// broker B alone holds and leaves out of its aggregates over two unit codes, without a warning
/// Clause: 5.5.14, 5.7.4.4, 4.5.19, 6.3.17
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7481_a_request_following_an_entity_map_aggregates_the_same_parts() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    let left_out_id = namespace.urn("Room", 2)?;
    broker
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 30, 27)?)
        .send()
        .await?
        .created()?;
    broker_b
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 0, 21)?)
        .send()
        .await?
        .created()?;
    broker_b
        .temporal()
        .create_or_update(&mixing_units(&left_out_id, &room_type, 21)?)
        .send()
        .await?
        .created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, Some(3_600_000))?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let reading = broker.with_heads().with_accept(Accept::any());
    let pick = Lists::picking("id,type,temperature")?.pick;
    let expect_both = |rooms: &[AggregatedTemporalEntity<Projected>], request: &str| -> Result<()> {
        expect_that!(rooms, len(eq(2)), "{request}");
        for (id, average) in [(&room_id, 24), (&left_out_id, 21)] {
            let room = rooms.iter().find(|room| room.id.as_ref() == Some(id)).or_fail()?;
            expect_that!(
                room,
                has_aggregate("temperature", AggregationMethod::Avg, all!(len(eq(1)), nth(0, period().value(average)))),
                "{request}"
            );
        }
        Ok(())
    };
    let first = reading
        .temporal()
        .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
        .entity_type(&room_type)
        .maybe_pick(pick.clone())
        .entity_map(&EntityMapRequest::returned())
        .send()
        .await?;
    expect_both(first.outcome.items(), "the first request")?;
    expect_that!(first.head.headers().get("ngsild-warning"), none());
    let map = first.outcome.entity_map().valid().or_fail()?;
    for request in ["the second request", "the third request"] {
        let following = reading
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
            .entity_type(&room_type)
            .maybe_pick(pick.clone())
            .entity_map(&EntityMapRequest::reuse(map.clone()))
            .send()
            .await?;
        expect_both(following.outcome.items(), request)?;
        expect_that!(following.head.headers().get("ngsild-warning"), none(), "{request}");
    }
    Ok(())
}
