//! A time value keys its group in the spelling it is served in.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=zone over a Room moving 20 while its zone is the Time
/// 08:00:00Z, 30 while it is the `DateTime` 2024-01-01T00:00:00.500Z and 40 while it is the Date 2024-01-01 answer the
/// speed average of each under the key 08:00:00Z, 2024-01-01T00:00:00.500Z and 2024-01-01
/// Clause: 4.6.3, 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them; it keys a group by the value every other
/// read answers
#[gtest]
#[tokio::test]
async fn a_ext_agg_0012_a_time_value_keys_its_group_as_it_is_served() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let evolution = format!(
        r#"{{"id": "{}", "type": "{}",
            "speed": [
                {{"type": "Property", "value": 20, "observedAt": "2024-01-01T08:30:00Z"}},
                {{"type": "Property", "value": 30, "observedAt": "2024-01-01T09:30:00Z"}},
                {{"type": "Property", "value": 40, "observedAt": "2024-01-01T10:30:00Z"}}],
            "zone": [
                {{"type": "Property", "value": {{"@type": "Time", "@value": "08:00:00Z"}}, "observedAt": "2024-01-01T08:00:00Z"}},
                {{"type": "Property", "value": {{"@type": "DateTime", "@value": "2024-01-01T00:00:00.500Z"}}, "observedAt": "2024-01-01T09:00:00Z"}},
                {{"type": "Property", "value": {{"@type": "Date", "@value": "2024-01-01"}}, "observedAt": "2024-01-01T10:00:00Z"}}]}}"#,
        room.id, room.entity_type
    );
    let created = raw_temporal::create(&broker, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let grouping = [
        ("timerel", "after"),
        ("timeAt", "2024-01-01T00:00:00Z"),
        ("attrs", "speed"),
        ("format", "groupedValues"),
        ("aggrMethods", "avg"),
        ("aggrGroupBy", "zone"),
    ];
    for (answer, answered) in room.read(&broker, &grouping).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        expect_that!(answer.body(), json_count(&format!("{answered}.speed.avg"), 3), "{answered}");
        for (key, average) in [("08:00:00Z", 20), ("2024-01-01T00:00:00.500Z", 30), ("2024-01-01", 40)] {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.speed.avg['{key}'][0][0]"), average),
                "{answered} {key}"
            );
        }
    }
    Ok(())
}
