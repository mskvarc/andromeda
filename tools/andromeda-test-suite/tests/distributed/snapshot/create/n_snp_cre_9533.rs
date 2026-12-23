//! A capture without lastN keeps the later version of an instance under an id a broker gave it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    minted_instance_id::minted_instance_id,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::rooms_at,
    shared_instance::{HeldTemperatures, expect_captured},
};
use googletest::prelude::*;
use ngsi_ld::{query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: broker A holds one temperature of a Room as 1, observed at 08:00, and the peer broker B the same `instanceId`,
/// one in the form Andromeda makes up, as 2, observed at 20:00. Each holds 1,100 others observed before 20:00 at seconds
/// of its own, which are more than one answer holds. A Snapshot with one temporal query without `lastN` holds the 2 at
/// 20:00, no temperature at 08:00, and 2,201 temperatures
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.2.2, 4.5.5.3, 6.3.10
#[gtest]
#[tokio::test]
async fn n_snp_cre_9533_a_capture_keeps_the_later_version_under_an_id_a_broker_gave() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let instance_id = minted_instance_id(1)?;
    let held = HeldTemperatures::default;
    held().named(&instance_id, 1, 8)?.each_second(600..1_700)?.hold(&broker, &room).await?;
    held().each_second(1_700..2_800)?.named(&instance_id, 2, 20)?.hold(&broker_b, &room).await?;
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
    expect_captured(&broker, &snapshot_id, &room, 2_201, &[(8, None), (20, Some(2))]).await?;
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
