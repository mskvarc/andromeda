//! Several Scopes at once name no group.

use andromeda_test_suite::{
    broker,
    grouped_averages::{expect_averages_asking, expect_no_group},
    namespace::Namespace,
    room_readings::Room,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// Pins: over a Room whose speeds are 10 at 07:00, 20 at 09:00 and 30 at 11:00 and which is in the Scopes `/a` and `/b`
/// at once from 06:00 and in `/a` alone from 08:00, Retrieve and Query as `groupedValues` avg by scope answer 400
/// `BadRequestData` naming `scope`, and over the window from 08:30, which no instance of both Scopes lies in, 25 under
/// `/a`
/// Clause: 4.18, 4.5.19, 5.7.3.4, 5.7.4.4, 5.5.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Clause 4.18 represents several Scopes
/// as an array, and a group is named by one text
#[gtest]
#[tokio::test]
async fn a_ext_agg_9624_several_scopes_at_once_name_no_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let scopes = r#""scope": [
        {"type": "Property", "value": ["/a", "/b"], "observedAt": "2026-11-06T06:00:00Z"},
        {"type": "Property", "value": "/a", "observedAt": "2026-11-06T08:00:00Z"}]"#;
    hold(&broker, &room, &format!("{SPEEDS}, {scopes}")).await?;
    expect_no_group(&broker, &room, "scope", ("BadRequestData", "scope")).await?;
    let in_one_scope = [
        ("timerel", "after"),
        ("timeAt", "2026-11-06T08:30:00Z"),
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg"),
        ("aggrGroupBy", "scope"),
    ];
    expect_averages_asking(&broker, &room, &in_one_scope, &[("/a", 25.0)]).await
}
