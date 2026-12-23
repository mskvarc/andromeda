//! A temporal capture keeps the last n instances of what this broker and a source hold together.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: a Snapshot on broker A whose one temporal query has `lastN` 2, over an inclusive registration of peer broker B,
/// holds of each Room, read without `lastN`, the two temperatures the same query with `lastN` 2 answers live: 10 and 12
/// of the Room whose 8 and 12 broker A holds and whose 9 and 10 broker B holds, and of the one they hold the other way
/// round, and 9 and 10 of the Room either holds alone with 8, 9 and 10, each temperature observed at its hour
/// Clause: 5.16.1.4, 5.7.4.4, 5.2.21
#[gtest]
#[tokio::test]
async fn n_snp_cre_9509_a_temporal_capture_keeps_the_last_n_instances_this_broker_and_a_source_hold_together() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let at_hours = |hours: &[u32]| -> Vec<Reading> { hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour), *hour)).collect() };
    let mut expected = Vec::new();
    for (number, here, there, last) in [
        (1, &[8, 12][..], &[9, 10][..], [10, 12]),
        (2, &[9, 10], &[8, 12], [10, 12]),
        (3, &[], &[8, 9, 10], [9, 10]),
        (4, &[8, 9, 10], &[], [9, 10]),
    ] {
        let room = Room::of(&namespace, number)?;
        for (holder, hours) in [(&broker, here), (&broker_b, there)] {
            if !hours.is_empty() {
                room.hold(holder, &at_hours(hours)).await?;
            }
        }
        expected.push((room.id, last.to_vec()));
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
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
