//! A deletion ends the value of a key whichever broker holds it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    deleted_zones::{NORTH_ALONE, SPEEDS_AROUND, delete_zone, expect_north_until_deleted, north_beside_south},
    namespace::Namespace,
    recording_relay::RecordingRelay,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::hold,
};
use googletest::prelude::*;

/// Pins: over Rooms whose zone is north from 08:00 until a second broker deletes it through the Core API, and whose speeds
/// are 20 before the deletion and 30 long after it, Retrieve and Query as `groupedValues` avg by zone answer 20 under north
/// and 30 under `@none`, and 30 under `@none` alone where the window opens after the deletion, whether the second broker
/// holds the whole Room or the zone alone. A Room with a zone of the south in a dataset of its own answers 30 under south
/// Clause: 4.5.5.1, 4.5.7, 4.5.19, 4.8, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A
/// deletion through the Core API carries a `deletedAt` and no `observedAt`
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9641_a_deletion_at_a_source_ends_the_value_of_a_key() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, second) = (broker::front()?, broker::client(BrokerRole::Edge)?);
    let relay = RecordingRelay::start(BrokerRole::Edge)?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let beside = north_beside_south(&namespace.urn_text("Dataset", "a"));
    let there = Room::of(&namespace, 1)?;
    hold(&second, &there, &format!("{SPEEDS_AROUND}, {NORTH_ALONE}")).await?;
    let in_parts = Room::of(&namespace, 2)?;
    hold(&broker, &in_parts, SPEEDS_AROUND).await?;
    hold(&second, &in_parts, NORTH_ALONE).await?;
    let of_two_datasets = Room::of(&namespace, 3)?;
    hold(&broker, &of_two_datasets, SPEEDS_AROUND).await?;
    hold(&second, &of_two_datasets, &beside).await?;
    for (room, then) in [(&there, "@none"), (&in_parts, "@none"), (&of_two_datasets, "south")] {
        delete_zone(&second, room).await?;
        expect_north_until_deleted(&broker, room, then).await?;
    }
    Ok(())
}
