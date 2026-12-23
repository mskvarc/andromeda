//! A capture without lastN keeps the later version of an instance where this broker's part takes several pages.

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

/// Pins: broker A holds 1,100 temperatures of a Room from 09:00 on, more than one answer holds, and one observed at 12:00
/// that the peer broker B holds under the same `instanceId`. A Snapshot with one temporal query without `lastN` holds the
/// version of broker B where that is observed at 20:00, and the one of broker A where the other is observed at 08:00, and
/// 1,101 temperatures either way
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 6.3.10
#[gtest]
#[tokio::test]
async fn n_snp_cre_9526_a_capture_keeps_the_later_version_where_the_part_held_here_takes_several_pages() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for (hour, hours) in [(20, [(8, None), (12, None), (20, Some(2))]), (8, [(8, None), (12, Some(1)), (20, None)])] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let held = HeldTemperatures::default;
        held().each_second(0..1_100)?.shared(&namespace, 1, 12)?.hold(&broker, &room).await?;
        held().shared(&namespace, 2, hour)?.hold(&broker_b, &room).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
                .entities([room.entity_type.as_str()])
                .build()?],
        )
        .await?;
        expect_captured(&broker, &snapshot_id, &room, 1_101, &hours).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
