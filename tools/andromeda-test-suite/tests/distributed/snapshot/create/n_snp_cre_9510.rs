//! A temporal capture keeps the last n instances of what two sources hold together.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::numbered_rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: a Snapshot on broker A, which holds no Room, whose one temporal query has `lastN` 2, over inclusive
/// registrations of the peer brokers B and C, holds of each Room, read without `lastN`, the two temperatures the same
/// query with `lastN` 2 answers live: 10 and 12 of the Room whose 8 and 12 broker B holds and whose 9 and 10 broker C
/// holds, and 10 and 11 of the one whose 9 broker B holds and whose 8, 10 and 11 broker C holds
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21
#[gtest]
#[tokio::test]
async fn n_snp_cre_9510_a_temporal_capture_keeps_the_last_n_instances_two_sources_hold_together() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (broker_b, broker_c) = (broker::client(BrokerRole::B)?, broker::client(BrokerRole::C)?);
    let at_hours = |hours: &[u32]| -> Vec<Reading> { hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour), *hour)).collect() };
    let mut expected = Vec::new();
    for (number, at_b, at_c, last) in [(1, &[8, 12][..], &[9, 10][..], [10, 12]), (2, &[9], &[8, 10, 11], [10, 11])] {
        let room = Room::of(&namespace, number)?;
        room.hold(&broker_b, &at_hours(at_b)).await?;
        room.hold(&broker_c, &at_hours(at_c)).await?;
        expected.push((room.id, last.to_vec()));
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for (number, peer) in [(1, PeerRole::B), (2, PeerRole::C)] {
        let registration = numbered_rooms_at(&namespace, number, broker::peer(peer)?, None)?;
        broker.registrations().register(&registration).send().await?;
    }
    let rooms = namespace.entity_type("Room")?;
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last_two = window.clone().with_last_n(NonZeroU64::new(2).or_fail()?);
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(last_two.clone()).entities([rooms.as_str()]).build()?],
    )
    .await?;
    let reader = broker.with_accept(Accept::any());
    expect_that!(values(reader.temporal(), &rooms, "temperature", last_two).await?, eq(&expected), "live");
    expect_that!(
        values(reader.on_snapshot(&snapshot_id).temporal(), &rooms, "temperature", window).await?,
        eq(&expected),
        "captured"
    );
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
