//! Values reading as one text are one group.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=zone over a Room moving 10 before its zone is recorded,
/// 20 while it is the String @none, 30 while it is the `DateTime` 2024-01-01T00:00:00Z and 50 while it is the String of
/// that text answer two groups, the speed average 15 under `@none` and 40 under 2024-01-01T00:00:00Z, and for the
/// `totalCount` 2 under each
/// Clause: 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The groups are the members of a JSON
/// object, whose names are unique (IETF RFC 8259 section 4)
#[gtest]
#[tokio::test]
async fn a_ext_agg_0013_values_reading_as_one_text_are_one_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let evolution = format!(
        r#"{{"id": "{}", "type": "{}",
            "speed": [
                {{"type": "Property", "value": 10, "observedAt": "2024-01-01T07:00:00Z"}},
                {{"type": "Property", "value": 20, "observedAt": "2024-01-01T08:30:00Z"}},
                {{"type": "Property", "value": 30, "observedAt": "2024-01-01T09:30:00Z"}},
                {{"type": "Property", "value": 50, "observedAt": "2024-01-01T10:30:00Z"}}],
            "zone": [
                {{"type": "Property", "value": "@none", "observedAt": "2024-01-01T08:00:00Z"}},
                {{"type": "Property", "value": {{"@type": "DateTime", "@value": "2024-01-01T00:00:00Z"}}, "observedAt": "2024-01-01T09:00:00Z"}},
                {{"type": "Property", "value": "2024-01-01T00:00:00Z", "observedAt": "2024-01-01T10:00:00Z"}}]}}"#,
        room.id, room.entity_type
    );
    let created = raw_temporal::create(&broker, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let grouping = [
        ("timerel", "after"),
        ("timeAt", "2024-01-01T00:00:00Z"),
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg,totalCount"),
        ("aggrGroupBy", "zone"),
    ];
    for (answer, answered) in room.read(&broker, &grouping).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        for (key, average) in [("@none", 15), ("2024-01-01T00:00:00Z", 40)] {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.speed.avg['{key}'][0][0]"), average),
                "{answered} {key}"
            );
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.speed.totalCount['{key}'][0][0]"), 2),
                "{answered} {key}"
            );
        }
        for method in ["avg", "totalCount"] {
            expect_that!(answer.body(), json_count(&format!("{answered}.speed.{method}"), 2), "{answered}");
        }
    }
    Ok(())
}
