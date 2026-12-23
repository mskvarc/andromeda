//! The Scope in force groups the instances of an Entity alike, whichever broker holds the Scope and whichever the
//! instances.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    grouped_averages::{expect_averages, expect_no_group},
    namespace::Namespace,
    recording_relay::RecordingRelay,
    room_readings::Room,
    scoped_speeds::{BY_SCOPE, SCOPES},
    shared_averages::rooms_at,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// The `name` of a Room, given the day before the window every Room is read over.
const NAME: &str = r#""name": [{"type": "Property", "value": "Hall", "observedAt": "2026-11-05T00:00:00Z"}]"#;

/// The Scope of a Room from 06:00 on, alone.
fn in_scope(scope: &str) -> String {
    format!(r#""scope": [{{"type": "Property", "value": "{scope}", "observedAt": "2026-11-06T06:00:00Z"}}]"#)
}

/// Pins: over Rooms whose speeds are 10 at 07:00, 20 at 09:00 and 30 at 11:00 and which are in the Scope `/a` from 08:00
/// and in `/b` from 10:00, Retrieve and Query with attrs=speed as `groupedValues` avg by scope answer 10 under `@none`, 20
/// under `/a` and 30 under `/b`, whether a second broker holds the whole Room, the Scope alone beside a name given before
/// the window, or the speeds alone. A Room in `/a` here and in `/b` there from one instant on answers 400
/// `BadRequestData` naming `scope`
/// Clause: 4.18, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Clause 4.18 has the values of `scope`
/// merged "when combining the results of distributed queries"
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9623_the_scope_in_force_groups_alike_whichever_broker_holds_it() -> Result<()> {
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
    let there = Room::of(&namespace, 1)?;
    hold(&second, &there, &format!("{SPEEDS}, {SCOPES}")).await?;
    let scoped_there = Room::of(&namespace, 2)?;
    hold(&broker, &scoped_there, SPEEDS).await?;
    hold(&second, &scoped_there, &format!("{NAME}, {SCOPES}")).await?;
    let scoped_here = Room::of(&namespace, 3)?;
    hold(&broker, &scoped_here, &format!("{NAME}, {SCOPES}")).await?;
    hold(&second, &scoped_here, SPEEDS).await?;
    for room in [&there, &scoped_there, &scoped_here] {
        expect_averages(&broker, room, "scope", &BY_SCOPE).await?;
    }
    let in_both = Room::of(&namespace, 4)?;
    hold(&broker, &in_both, &format!("{SPEEDS}, {}", in_scope("/a"))).await?;
    hold(&second, &in_both, &format!("{NAME}, {}", in_scope("/b"))).await?;
    expect_no_group(&broker, &in_both, "scope", ("BadRequestData", "scope")).await
}
