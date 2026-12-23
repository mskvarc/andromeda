//! Grouping by the Scope puts each instance under the Scope in force at its instant.

use andromeda_test_suite::{
    broker,
    grouped_averages::{expect_averages, expect_averages_asking},
    namespace::Namespace,
    room_readings::Room,
    scoped_speeds::{BY_SCOPE, SCOPES},
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: over a Room whose speeds are 10 at 07:00, 20 at 09:00 and 30 at 11:00 and which is in the Scope `/a` from 08:00
/// and in `/b` from 10:00, Retrieve and Query as `groupedValues` avg by scope answer 10 under `@none`, 20 under `/a` and 30
/// under `/b`; a window opening at 08:30 answers the last two. A second Room, in `/a` from 06:00 and in no Scope from
/// 08:00, answers 10 under `/a` and 25 under `@none`, and a third, whose Scope is written `a` at 06:00 and `/a` at 10:00,
/// answers 20 under `/a` alone
/// Clause: 4.18, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A Scope is valid from the time it has
/// been set until it is explicitly removed, and its leading `/` is optional
#[gtest]
#[tokio::test]
async fn a_ext_agg_9623_an_instance_is_grouped_by_the_scope_in_force_at_its_instant() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (moved, removed, respelled) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?);
    let set = |scope: &str, hour: &str| format!(r#"{{"type": "Property", "value": "{scope}", "observedAt": "2026-11-06T{hour}:00:00Z"}}"#);
    hold(&broker, &moved, &format!("{SPEEDS}, {SCOPES}")).await?;
    hold(
        &broker,
        &removed,
        &format!(r#"{SPEEDS}, "scope": [{}, {}]"#, set("/a", "06"), set("urn:ngsi-ld:null", "08")),
    )
    .await?;
    hold(&broker, &respelled, &format!(r#"{SPEEDS}, "scope": [{}, {}]"#, set("a", "06"), set("/a", "10"))).await?;
    expect_averages(&broker, &moved, "scope", &BY_SCOPE).await?;
    let from_the_middle = [
        ("timerel", "after"),
        ("timeAt", "2026-11-06T08:30:00Z"),
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg"),
        ("aggrGroupBy", "scope"),
    ];
    expect_averages_asking(&broker, &moved, &from_the_middle, &[("/a", 20.0), ("/b", 30.0)]).await?;
    expect_averages(&broker, &removed, "scope", &[("/a", 10.0), ("@none", 25.0)]).await?;
    expect_averages(&broker, &respelled, "scope", &[("/a", 20.0)]).await
}
