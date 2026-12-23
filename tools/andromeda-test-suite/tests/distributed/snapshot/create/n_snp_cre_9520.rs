//! A capture of the last n keeps the later version of an instance where this broker holds it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::rooms_at,
    shared_instance::{HeldTemperatures, expect_captured},
};
use googletest::prelude::*;
use ngsi_ld::{query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: broker A and the peer broker B hold one temperature of a Room under one `instanceId`, here as 2, observed at
/// 20:00, and at B as 1, observed at 08:00. B holds 1,098 others from 09:00 on, which with it are more than one answer
/// holds, and broker A a temperature of 5 at 07:00. A Snapshot whose one temporal query has `lastN` 1100 holds the 2 at
/// 20:00, no temperature at 08:00, and the 5, the 1,100th instance of the Room
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 5.2.21
/// Recorded: "the one with the most recent `observedAt`" is provided where the data conflicts, whichever answer comes
/// last, and an instance held in two versions is one of the last n
#[gtest]
#[tokio::test]
async fn n_snp_cre_9520_a_capture_of_the_last_n_keeps_the_later_version_this_broker_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let held = HeldTemperatures::default;
    held().at(5, 7)?.shared(&namespace, 2, 20)?.hold(&broker, &room).await?;
    held().shared(&namespace, 1, 8)?.each_second(0..1_098)?.hold(&broker_b, &room).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let last = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?).with_last_n(NonZeroU64::new(1_100).or_fail()?);
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(last).entities([room.entity_type.as_str()]).build()?],
    )
    .await?;
    expect_captured(&broker, &snapshot_id, &room, 1_100, &[(7, Some(5)), (8, None), (20, Some(2))]).await?;
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
