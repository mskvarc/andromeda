//! The value in effect names the group of each instance over many histories two brokers share.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    drawn_zones::{DrawnZones, speeds},
    grouped_averages::expect_counts,
    namespace::Namespace,
    recording_relay::RecordingRelay,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    zoned_rooms::hold,
};
use googletest::prelude::*;

/// Pins: over 8 Rooms with 72 speeds here and drawn histories of up to 39 zones in three datasets, several at one instant,
/// of which a second broker holds every other one, Retrieve and Query as `groupedValues` totalCount by zone answer the
/// number of speeds each zone was in effect at, over the whole history and over a window that opens at 09:05, between two
/// instants the zones change at
/// Clause: 4.5.5.1, 4.5.5.3, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Its documentation says which of
/// several instances is in effect
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9644_each_instance_is_counted_under_the_value_in_effect_two_brokers_hold() -> Result<()> {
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
    let from_the_middle = [("timerel", "after"), ("timeAt", "2026-11-06T09:05:00Z")];
    for (number, seed) in (1..).zip(20..28) {
        let room = Room::of(&namespace, number)?;
        let zones = DrawnZones::drawn(seed)?;
        let (here, there) = zones.halves();
        hold(&broker, &room, &format!("{}, {}", speeds(), here.member(&namespace))).await?;
        hold(&second, &room, &there.member(&namespace)).await?;
        for (window, opening) in [(WINDOW, 0), (from_the_middle, 545)] {
            let counts = zones.counts(opening);
            let counts: Vec<(&str, f64)> = counts.iter().map(|(zone, count)| (zone.as_str(), *count)).collect();
            expect_counts(&broker, &room, window, "zone", &counts).await?;
        }
    }
    Ok(())
}
