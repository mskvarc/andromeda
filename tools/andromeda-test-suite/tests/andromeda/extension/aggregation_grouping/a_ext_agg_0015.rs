//! A vocabulary term keys its group as the request context names it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query by zone and hour over a Room moving 20 while its zone is the
/// `VocabProperty` north, 40 while it is the String north and 60 while it is the `VocabProperty` south answer two groups,
/// north with the averages 20 and 40 of two hours in their order and south with 60; over the whole range, whose one period
/// both a term and a String key as north, they answer north with 30, the average over both, and south with 60
/// Clause: 4.5.19, 4.5.20, 5.5.7, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. The groups are the members of a JSON
/// object, whose names are unique (IETF RFC 8259 section 4), so the values reading as one name are one group
#[gtest]
#[tokio::test]
async fn a_ext_agg_0015_a_vocabulary_term_keys_its_group_as_the_context_names_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let evolution = format!(
        r#"{{"id": "{}", "type": "{}",
            "speed": [
                {{"type": "Property", "value": 20, "observedAt": "2024-01-01T08:30:00Z"}},
                {{"type": "Property", "value": 40, "observedAt": "2024-01-01T09:30:00Z"}},
                {{"type": "Property", "value": 60, "observedAt": "2024-01-01T10:30:00Z"}}],
            "zone": [
                {{"type": "VocabProperty", "vocab": "north", "observedAt": "2024-01-01T08:00:00Z"}},
                {{"type": "Property", "value": "north", "observedAt": "2024-01-01T09:00:00Z"}},
                {{"type": "VocabProperty", "vocab": "south", "observedAt": "2024-01-01T10:00:00Z"}}]}}"#,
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
    for (answer, answered) in room.read(&broker, &[grouping.as_slice(), &[("aggrPeriodDuration", "PT1H")]].concat()).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        expect_that!(answer.body(), json_count(&format!("{answered}.speed.avg"), 2), "{answered}");
        for (element, average) in [("north'][0]", 20), ("north'][1]", 40), ("south'][0]", 60)] {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.speed.avg['{element}[0]"), average),
                "{answered} {element}"
            );
        }
    }
    for (answer, answered) in room.read(&broker, &grouping).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        expect_that!(answer.body(), json_count(&format!("{answered}.speed.avg"), 2), "{answered}");
        for (zone, average) in [("north", 30), ("south", 60)] {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.speed.avg.{zone}[0][0]"), average),
                "{answered} {zone}"
            );
        }
    }
    Ok(())
}
