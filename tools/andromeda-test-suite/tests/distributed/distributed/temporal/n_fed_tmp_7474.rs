//! An entity its only source leaves out of its aggregates over an Attribute the client leaves out is still answered.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::{Lists, hourly},
    shared_averages::{AskedAverage, expect_average, mixing_units, rooms_at, temperature_at},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::evolution::AggregationMethod,
};

/// Pins: over two Rooms only broker B holds, one of them with a load recorded in two unit codes within the hour, Retrieve
/// and Query as `aggregatedValues` avg answer that Room's temperature average 21 without a warning under
/// pick=id,type,temperature and under omit=load, and Query with count answers and counts both Rooms
/// Clause: 5.7.3.4, 5.7.4.4, 5.7.4.5, 4.21, 4.5.19, 6.3.13
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7474_an_entity_its_only_source_leaves_out_of_its_aggregates_is_still_answered() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_id = namespace.urn("Room", 1)?;
    let room_type = namespace.entity_type("Room")?;
    broker_b
        .temporal()
        .create_or_update(&mixing_units(&room_id, &room_type, 21)?)
        .send()
        .await?
        .created()?;
    let other = temperature_at(&namespace.urn("Room", 2)?, &room_type, 0, 25)?;
    broker_b.temporal().create_or_update(&other).send().await?.created()?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for lists in [Lists::picking("id,type,temperature")?, Lists::omitting("load")?] {
        let page = broker
            .with_accept(Accept::any())
            .temporal()
            .query_projected_aggregated(hourly(AggregationMethod::Avg)?)
            .entity_type(&room_type)
            .maybe_pick(lists.pick.clone())
            .maybe_omit(lists.omit.clone())
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!(page.items(), len(eq(2)), "under {lists:?}");
        expect_that!(page.total(), some(eq(2)), "under {lists:?}");
        expect_average(&broker, (&room_id, &room_type), &AskedAverage::under(lists), "temperature", 21).await?;
    }
    Ok(())
}
