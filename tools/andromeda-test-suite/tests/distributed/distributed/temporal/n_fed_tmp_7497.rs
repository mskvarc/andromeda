//! A single number only a source holds has an empty standard deviation, and refuses nothing.

use andromeda_test_suite::{
    aggregation_matcher::has_aggregate,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, hourly},
    shared_averages::{rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::evolution::{AggregationMethod, TemporalAttributeName},
};

/// Pins: over a Room only broker B holds, with a single temperature, Retrieve and Query as `aggregatedValues` stddev under
/// attrs=temperature and under pick=id,type,temperature answer the Room with an empty stddev, no `totalCount` the client
/// did not ask for, and no warning
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.0, 4.5.19.1
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7497_a_single_number_only_a_source_holds_has_an_empty_standard_deviation() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker_b
        .temporal()
        .create_or_update(&temperature_at(&room_id, &room_type, 0, 21)?)
        .send()
        .await?
        .created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let heads = broker.with_heads().with_accept(Accept::any());
    let deviating = || {
        all!(
            has_aggregate("temperature", AggregationMethod::Stddev, len(eq(0))),
            not(has_aggregate("temperature", AggregationMethod::TotalCount, anything()))
        )
    };
    for (attrs, pick) in [
        (Some(vec!["temperature".parse::<TemporalAttributeName>()?]), None),
        (None, Lists::picking("id,type,temperature")?.pick),
    ] {
        let retrieved = heads
            .temporal()
            .retrieve_projected_aggregated(&room_id)
            .selection(hourly(AggregationMethod::Stddev)?)
            .maybe_attrs(attrs.clone())
            .maybe_pick(pick.clone())
            .send()
            .await?;
        expect_that!(retrieved.outcome.body(), deviating(), "retrieved under {attrs:?} and {pick:?}");
        expect_that!(retrieved.head.headers().get("ngsild-warning"), none(), "retrieved under {attrs:?} and {pick:?}");
        let queried = heads
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Stddev)?)
            .entity_type(&room_type)
            .maybe_attrs(attrs.clone())
            .maybe_pick(pick.clone())
            .send()
            .await?;
        expect_that!(queried.outcome.items(), len(eq(1)), "queried under {attrs:?} and {pick:?}");
        expect_that!(queried.outcome.items().first().or_fail()?, deviating(), "queried under {attrs:?} and {pick:?}");
        expect_that!(queried.head.headers().get("ngsild-warning"), none(), "queried under {attrs:?} and {pick:?}");
    }
    Ok(())
}
