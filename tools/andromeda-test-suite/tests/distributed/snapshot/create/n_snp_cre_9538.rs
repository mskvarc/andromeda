//! A capture over createdAt or modifiedAt keeps the version of an instance modified later, on whichever page it comes.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    evolution_matcher::instance_id_at,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::rooms_at,
    shared_instance::{HeldTemperatures, expect_captured},
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Attribute, Property},
    query::temporal_query::{TemporalProperty, TemporalQuery},
    snapshot::QueryDocument,
};
use std::num::NonZeroU64;

/// Pins: the peer broker B created a temperature of a Room, then 1,000 others and then 100, which are more than one answer
/// holds. Broker A created the temperature under the same `instanceId` as 2 after that, and broker B changed its own to 3
/// at last, both observed at 08:00. A Snapshot with one temporal query over `createdAt`, and one over `modifiedAt`, with and
/// without `lastN`, holds 1,101 temperatures and at 08:00 what the live query answers there: the 3 alone
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.5.3, 6.3.10
#[gtest]
#[tokio::test]
async fn n_snp_cre_9538_a_capture_over_created_at_keeps_the_version_modified_later() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let held = HeldTemperatures::default;
    held().shared(&namespace, 1, 8)?.hold(&broker_b, &room).await?;
    held().each_second(0..1_000)?.hold(&broker_b, &room).await?;
    held().each_second(1_000..1_100)?.hold(&broker_b, &room).await?;
    held().shared(&namespace, 2, 8)?.hold(&broker, &room).await?;
    let shared = broker.with_accept(Accept::any()).temporal().retrieve(&room.id).send().await?;
    let shared = instance_id_at(shared.body(), &"temperature".parse()?, 0)?;
    let changed = Attribute::from(Property::builder(3).observed_at("2026-11-06T08:00:00Z".parse()?).build()?);
    broker_b
        .temporal()
        .modify_instance(&room.id, &"temperature".parse()?, &shared, &changed)
        .send()
        .await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let morning = TemporalQuery::between("2026-11-06T08:00:00Z".parse()?, "2026-11-06T08:01:00Z".parse()?);
    let live = values(broker.with_accept(Accept::any()).temporal(), &room.entity_type, "temperature", morning).await?;
    expect_that!(live, eq(&[(room.id.clone(), vec![3])]));
    for property in [TemporalProperty::CreatedAt, TemporalProperty::ModifiedAt] {
        let whole = TemporalQuery::after("2020-01-01T00:00:00Z".parse()?).with_time_property(property);
        for window in [whole.clone(), whole.with_last_n(NonZeroU64::new(2_000).or_fail()?)] {
            let snapshot_id = capture(
                &broker,
                &namespace,
                [QueryDocument::temporal_builder(window).entities([room.entity_type.as_str()]).build()?],
            )
            .await?;
            expect_captured(&broker, &snapshot_id, &room, 1_101, &[(8, Some(3))]).await?;
            broker.snapshots().delete(&snapshot_id).send().await?;
        }
    }
    Ok(())
}
