//! Of the Scopes one request wrote, the one observed last is in force on `createdAt` and `modifiedAt`.

use andromeda_test_suite::{
    broker,
    grouped_averages::expect_averages_asking,
    namespace::Namespace,
    room_readings::Room,
    scoped_speeds::SCOPES,
    zoned_rooms::{SPEEDS, hold},
};
use googletest::prelude::*;

/// The Scope of a Room in `/a` from 08:00 and in none from 10:00.
const REMOVED: &str = r#""scope": [
    {"type": "Property", "value": "/a", "observedAt": "2026-11-06T08:00:00Z"},
    {"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2026-11-06T10:00:00Z"}]"#;

/// The Scope of a Room written without its leading `/`.
const BARE: &str = r#""scope": [{"type": "Property", "value": "Madrid/Centro", "observedAt": "2026-11-06T06:00:00Z"}]"#;

/// Pins: over Rooms whose speeds 10, 20 and 30 one request writes together with their Scopes, `/a` observed at 08:00 and
/// then at 10:00 `/b`, or none, Retrieve and Query over `createdAt` and over `modifiedAt` as `groupedValues` avg by scope
/// answer 20 under `/b` and under `@none`. A Room in the Scope written `Madrid/Centro` answers 20 under `/Madrid/Centro`
/// Clause: 4.8, 4.18, 4.5.19, 5.7.3.4, 5.7.4.4
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The
/// broker gives every instance of a request one `createdAt` and one `modifiedAt`, and the Room was in one Scope after the
/// other
#[gtest]
#[tokio::test]
async fn a_ext_agg_9641_of_the_scopes_of_one_request_the_one_observed_last_is_in_force() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    for (number, (scopes, group)) in (1..).zip([(SCOPES, "/b"), (REMOVED, "@none"), (BARE, "/Madrid/Centro")]) {
        let room = Room::of(&namespace, number)?;
        hold(&broker, &room, &format!("{SPEEDS}, {scopes}")).await?;
        for timeproperty in ["createdAt", "modifiedAt"] {
            let grouped = [
                ("timerel", "after"),
                ("timeAt", "2020-01-01T00:00:00Z"),
                ("timeproperty", timeproperty),
                ("attrs", "speed"),
                ("format", "groupedValues"),
                ("aggrMethods", "avg"),
                ("aggrGroupBy", "scope"),
            ];
            expect_averages_asking(&broker, &room, &grouped, &[(group, 20.0)]).await?;
        }
    }
    Ok(())
}
