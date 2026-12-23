//! Two units within one group have no average, whichever values name the group.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query of the average with aggrGroupBy=zone over a Room moving 1 KMH before its
/// zone is recorded and 2 MTS while it is the String @none answer 400 `BadRequestData` naming both units, and with
/// aggrGroupBy=zone,unitCode the average of each unit under `@none`
/// Clause: 4.5.19, 5.7.3.4, 5.7.4.4, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. Clause 4.5.19 defines no conversion
/// between units, so an average over two is refused
#[gtest]
#[tokio::test]
async fn a_ext_agg_0014_two_units_within_one_group_have_no_average() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let evolution = format!(
        r#"{{"id": "{}", "type": "{}",
            "speed": [
                {{"type": "Property", "value": 1, "observedAt": "2024-01-01T07:00:00Z", "unitCode": "KMH"}},
                {{"type": "Property", "value": 2, "observedAt": "2024-01-01T08:30:00Z", "unitCode": "MTS"}}],
            "zone": [{{"type": "Property", "value": "@none", "observedAt": "2024-01-01T08:00:00Z"}}]}}"#,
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
    for (refused, answered) in room.read(&broker, &grouping).await? {
        expect_that!(refused.status(), eq(StatusCode::BAD_REQUEST), "{answered}");
        expect_that!(refused.body(), json_contains_text("$.type", "BadRequestData"));
        for unit in ["KMH", "MTS"] {
            expect_that!(refused.body(), json_contains_text("$.detail", unit));
        }
    }
    let by_unit = grouping.map(|(name, value)| (name, if name == "aggrGroupBy" { "zone,unitCode" } else { value }));
    for (answer, answered) in room.read(&broker, &by_unit).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        for (unit, average) in [("KMH", 1), ("MTS", 2)] {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.speed.avg['@none'].{unit}[0][0]"), average),
                "{answered} {unit}"
            );
        }
    }
    Ok(())
}
