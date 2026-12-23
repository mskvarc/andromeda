//! Of several values of a key at one instant one rule says which names the group, whichever broker holds each.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    coinciding_zones::{ZoneAtEight, zones},
    grouped_averages::expect_averages,
    namespace::Namespace,
    recording_relay::RecordingRelay,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: over Rooms whose speeds 10 at 07:00, 20 at 09:00 and 30 at 11:00 the broker holds and whose zone has two
/// instances at 08:00, Retrieve and Query as `groupedValues` avg by zone answer 10 under `@none` and 25 under one zone:
/// that of the default instance beside one of a dataset, whether a second broker holds both, the default one or the
/// other, and of two default instances the one modified last, which the second broker holds
/// Clause: 4.5.5.1, 4.5.5.3, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Its documentation says which of
/// several instances at one instant names the group
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9625_one_rule_names_the_group_of_zones_of_one_instant_at_two_brokers() -> Result<()> {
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
    let default = || ZoneAtEight::of_the_default("south");
    let named = || ZoneAtEight::within(namespace.urn_text("Dataset", "a"), "north");
    let given = [
        (vec![], vec![named(), default()], "south"),
        (vec![named()], vec![default()], "south"),
        (vec![default()], vec![named()], "south"),
        // The second broker is written to last, so the instance it holds is the one modified last.
        (vec![default()], vec![ZoneAtEight::of_the_default("west")], "west"),
    ];
    for (number, (here, there, zone)) in (1..).zip(given) {
        let room = Room::of(&namespace, number)?;
        let held_here = if here.is_empty() {
            SPEEDS.to_owned()
        } else {
            format!("{SPEEDS}, {}", zones(&here))
        };
        hold(&broker, &room, &held_here).await?;
        hold(&second, &room, &zones(&there)).await?;
        expect_averages(&broker, &room, "zone", &[("@none", 10.0), (zone, 25.0)]).await?;
    }
    Ok(())
}
