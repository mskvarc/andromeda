//! The Scope a source holds beside Attributes without an `observedAt` groups the instances held here.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    grouped_averages::{expect_averages, expect_averages_asking},
    namespace::Namespace,
    recording_relay::RecordingRelay,
    room_readings::Room,
    scoped_speeds::{BY_SCOPE, SCOPES},
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// The `name` of a Room, which nobody observed.
const NAME: &str = r#""name": [{"type": "Property", "value": "Hall"}]"#;

/// The Scope of a Room from 06:00 on.
const ALWAYS: &str = r#""scope": [{"type": "Property", "value": "/a", "observedAt": "2026-11-06T06:00:00Z"}]"#;

/// Pins: over Rooms whose speeds 10 at 07:00, 20 at 09:00 and 30 at 11:00 the broker holds and whose name without an
/// `observedAt` and whose Scope a second broker holds, Retrieve and Query as `groupedValues` avg by scope answer 20 under
/// `/a` for the Room that is in it from 06:00 on, and for the one one request put in `/a` from 08:00 and in `/b` from 10:00
/// 10 under `@none`, 20 under `/a` and 30 under `/b`, over `observedAt`, and over a window from 08:30 the last two
/// Clause: 4.8, 4.18, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A
/// query selects an Entity by its Attribute instances on one Temporal Property, and `createdAt` is the one all of them
/// carry
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9642_the_scope_beside_attributes_nobody_observed_groups_what_is_held_here() -> Result<()> {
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
    let (unmoved, moved) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    for (room, scopes) in [(&unmoved, ALWAYS), (&moved, SCOPES)] {
        hold(&broker, room, SPEEDS).await?;
        hold(&second, room, &format!("{NAME}, {scopes}")).await?;
    }
    expect_averages(&broker, &unmoved, "scope", &[("/a", 20.0)]).await?;
    expect_averages(&broker, &moved, "scope", &BY_SCOPE).await?;
    let from_the_middle = [
        ("timerel", "after"),
        ("timeAt", "2026-11-06T08:30:00Z"),
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg"),
        ("aggrGroupBy", "scope"),
    ];
    expect_averages_asking(&broker, &moved, &from_the_middle, &[("/a", 20.0), ("/b", 30.0)]).await
}
