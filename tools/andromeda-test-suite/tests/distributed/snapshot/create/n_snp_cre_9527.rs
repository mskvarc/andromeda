//! A capture without lastN keeps the later version of an instance this broker holds, whichever page of a source the
//! older one is on.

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
use ngsi_ld::{
    query::{EntitySplitting, q, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: broker A holds one temperature of a Room as 2, observed at 20:00, and the peer broker B the same `instanceId` as
/// 1, observed at 12:00, after 1,200 others from 09:00 on, which are more than one answer holds. A Snapshot with one
/// temporal query without `lastN`, whether or not a q every temperature meets filters it, holds the 2 at 20:00, no
/// temperature at 12:00, and 1,201 temperatures
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 6.3.10
/// Recorded: "the one with the most recent `observedAt`" is provided where the data conflicts, whichever answer comes last
#[gtest]
#[tokio::test]
async fn n_snp_cre_9527_a_capture_keeps_the_later_version_over_one_on_a_later_page_of_a_source() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for filter in [None, Some(q::attr("temperature").ge(0).build()?)] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let held = HeldTemperatures::default;
        held().shared(&namespace, 2, 20)?.hold(&broker, &room).await?;
        held().each_second(0..1_200)?.shared(&namespace, 1, 12)?.hold(&broker_b, &room).await?;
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
                .maybe_q(filter)
                .split_entities(EntitySplitting::Whole)
                .build()?],
        )
        .await?;
        expect_captured(&broker, &snapshot_id, &room, 1_201, &[(12, None), (20, Some(2))]).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
