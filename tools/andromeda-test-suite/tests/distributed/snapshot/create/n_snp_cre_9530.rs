//! A capture over modifiedAt keeps the version of an instance observed later, whichever was modified later.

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
    query::temporal_query::{TemporalProperty, TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: broker A and then the peer broker B are written one temperature of a Room under one `instanceId`, one of them as
/// 2, observed at 20:00, and the other as 1, observed at 12:00, whichever of them has it later. In between, B is written
/// 1,500 others in three writes, so its version is modified last and on a later page of its answer. A Snapshot with one
/// temporal query over `modifiedAt` without `lastN` holds the 2 at 20:00, no temperature at 12:00, and 1,501 temperatures
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 6.3.10
/// Recorded: "the one with the most recent `observedAt`" is provided, "and otherwise the one with the most recent
/// `modifiedAt`", so the window's Temporal Property decides nothing
#[gtest]
#[tokio::test]
async fn n_snp_cre_9530_a_capture_over_modified_at_keeps_the_version_observed_later() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let held = HeldTemperatures::default;
    let (earlier, later) = ((1, 12), (2, 20));
    for (first, last) in [(later, earlier), (earlier, later)] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        held().shared(&namespace, first.0, first.1)?.hold(&broker, &room).await?;
        for seconds in [0..500, 500..1_000, 1_000..1_500] {
            held().each_second(seconds)?.hold(&broker_b, &room).await?;
        }
        held().shared(&namespace, last.0, last.1)?.hold(&broker_b, &room).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let query = TemporalQuery::after("2020-01-01T00:00:00Z".parse()?).with_time_property(TemporalProperty::ModifiedAt);
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(query).entities([room.entity_type.as_str()]).build()?],
        )
        .await?;
        expect_captured(&broker, &snapshot_id, &room, 1_501, &[(12, None), (20, Some(2))]).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
