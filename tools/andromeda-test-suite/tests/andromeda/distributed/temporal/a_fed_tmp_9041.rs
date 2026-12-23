//! A Room keyed at a context source is read page by page, each period once.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    grouped_periods::{grouped_periods, range_end},
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
    shared_averages::rooms_at,
    zoned_rooms::{answer_zone, hold, source},
};
use chrono::{DateTime, TimeDelta, Utc};
use googletest::prelude::*;
use http::StatusCode;

/// The hours the Room is driven for, one speed each: past the 1,000 periods a page holds.
const HOURS: i64 = 1_200;

/// Pins: over a Room whose 1,200 hourly speeds the broker and whose zone, north and south from the hour 600 on, a source
/// holds, Retrieve and Query as `groupedValues` avg by zone and hour with attrs=speed answer 206 with 1,000 periods, whose
/// `Content-Range` ends where they do, and from there 200 with the 200 others: every period once, 600 in either zone
/// Clause: 6.3.10, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A key held elsewhere changes the group
/// of a period and never the page it is on
#[gtest]
#[tokio::test]
async fn a_fed_tmp_9041_a_room_keyed_elsewhere_is_read_each_period_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Edge)?;
    let room = Room::of(&namespace, 1)?;
    let opening: DateTime<Utc> = "2026-01-01T00:00:00Z".parse()?;
    let at = |hour: i64| (opening + TimeDelta::hours(hour)).format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let speeds: Vec<String> = (0..HOURS)
        .map(|hour| format!(r#"{{"type": "Property", "value": {}, "observedAt": "{}"}}"#, hour % 90, at(hour)))
        .collect();
    hold(&broker, &room, &format!(r#""speed": [{}]"#, speeds.join(","))).await?;
    let zone = |name: &str, hour: i64| format!(r#"{{"type": "Property", "value": "{name}", "observedAt": "{}"}}"#, at(hour));
    let source = source().await?;
    let zones = format!(r#""zone": [{}, {}]"#, zone("north", 0), zone("south", 600));
    answer_zone(&source, &room, ("after", &at(0)), &zones).await?;
    let in_effect = format!(r#""zone": [{}]"#, zone("south", 600));
    answer_zone(&source, &room, ("before", &at(1_000)), &in_effect).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    for retrieved in [true, false] {
        let mut from = at(0);
        let mut met = Vec::new();
        for (status, periods) in [(StatusCode::PARTIAL_CONTENT, 1_000), (StatusCode::OK, 200)] {
            let mut asking = vec![
                ("timerel", "after"),
                ("timeAt", from.as_str()),
                ("attrs", "speed"),
                ("format", "groupedValues"),
                ("aggrMethods", "avg"),
                ("aggrPeriodDuration", "PT1H"),
                ("aggrGroupBy", "zone"),
            ];
            let answer = if retrieved {
                raw_temporal::retrieve(&broker, &room.id, &asking).await?
            } else {
                asking.push(("type", room.entity_type.as_str()));
                raw_temporal::query(&broker, &asking).await?
            };
            expect_that!(answer.status(), eq(status), "from {from}, retrieved: {retrieved}");
            let page = grouped_periods(&answer, "speed", "avg")?;
            expect_that!(page, len(eq(periods)), "from {from}, retrieved: {retrieved}");
            met.extend(page);
            if status == StatusCode::PARTIAL_CONTENT {
                from = range_end(&answer)?;
                expect_that!(from, eq(&at(1_000)));
            }
        }
        met.sort_unstable();
        let expected: Vec<(String, String)> = {
            let mut every: Vec<(String, String)> = (0..HOURS)
                .map(|hour| (if hour < 600 { "north" } else { "south" }.to_owned(), at(hour)))
                .collect();
            every.sort_unstable();
            every
        };
        expect_that!(met == expected, eq(true), "retrieved: {retrieved}");
    }
    Ok(())
}
