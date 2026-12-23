//! A capture without lastN keeps the later version of an instance two sources hold, one of which answers in pages.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::numbered_rooms_at,
    shared_instance::{HeldTemperatures, expect_captured},
};
use googletest::prelude::*;
use ngsi_ld::{query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: the peer brokers B and C hold one temperature of a Room under one `instanceId`, one of them as 2, observed at
/// 20:00, and the other as 1, observed at 12:00, whichever of them has it later. B holds 1,100 others from 09:00 on, more
/// than one answer holds, C a temperature of 5 at 07:00, and broker A none. A Snapshot with one temporal query without
/// `lastN`, over an inclusive registration of each, holds the 2 at 20:00, no temperature at 12:00, the 5, and 1,102
/// temperatures
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 6.3.10
#[gtest]
#[tokio::test]
async fn n_snp_cre_9529_a_capture_keeps_the_later_version_of_two_sources_one_of_which_pages() -> Result<()> {
    let broker = broker::front()?;
    let (broker_b, broker_c) = (broker::client(BrokerRole::B)?, broker::client(BrokerRole::C)?);
    let (earlier, later) = ((1, 12), (2, 20));
    for (at_b, at_c) in [(earlier, later), (later, earlier)] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let shared = |(value, hour)| HeldTemperatures::default().shared(&namespace, value, hour);
        shared(at_b)?.each_second(0..1_100)?.hold(&broker_b, &room).await?;
        shared(at_c)?.at(5, 7)?.hold(&broker_c, &room).await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker)
            .registration(&namespace.registration_id(1)?)
            .registration(&namespace.registration_id(2)?);
        for (number, peer) in [(1, PeerRole::B), (2, PeerRole::C)] {
            broker
                .registrations()
                .register(&numbered_rooms_at(&namespace, number, broker::peer(peer)?, None)?)
                .send()
                .await?;
        }
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
                .entities([room.entity_type.as_str()])
                .build()?],
        )
        .await?;
        expect_captured(&broker, &snapshot_id, &room, 1_102, &[(7, Some(5)), (12, None), (20, Some(2))]).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
