//! A capture of the last n keeps the version of an instance modified later where observedAt doesn't decide.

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
use std::num::NonZeroU64;

/// Pins: broker A and the peer broker B hold one temperature of a Room under one `instanceId`, both observed at 08:00, as
/// 1 where it was written first and as 2 where it was written last. In between, B was written 1,500 others in three
/// writes. A Snapshot whose one temporal query has `timeproperty` `modifiedAt` and `lastN` 1501 holds the 2, whether
/// broker A or B was written it, and 1,501 temperatures
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 5.2.21
/// Recorded: "otherwise the one with the most recent `modifiedAt` `DateTime` shall be provided"
#[gtest]
#[tokio::test]
async fn n_snp_cre_9524_a_capture_of_the_last_n_keeps_the_version_modified_later() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let held = HeldTemperatures::default;
    for (first, last) in [(&broker_b, &broker), (&broker, &broker_b)] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        held().shared(&namespace, 1, 8)?.hold(first, &room).await?;
        for seconds in [0..500, 500..1_000, 1_000..1_500] {
            held().each_second(seconds)?.hold(&broker_b, &room).await?;
        }
        held().shared(&namespace, 2, 8)?.hold(last, &room).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let query = TemporalQuery::after("2020-01-01T00:00:00Z".parse()?)
            .with_time_property(TemporalProperty::ModifiedAt)
            .with_last_n(NonZeroU64::new(1_501).or_fail()?);
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(query).entities([room.entity_type.as_str()]).build()?],
        )
        .await?;
        expect_captured(&broker, &snapshot_id, &room, 1_501, &[(8, Some(2))]).await?;
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
