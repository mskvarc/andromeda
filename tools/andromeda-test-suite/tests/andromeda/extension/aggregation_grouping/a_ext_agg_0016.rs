//! A value no one text stands for names no group.

use andromeda_test_suite::{
    body_json::{json_contains_text, json_equals},
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a grouped temporal retrieve and query with aggrGroupBy=zone over a Room moving while its zone is a geometry, an
/// object, an array, a list, a `languageMap`, two objects of a Relationship, two terms of a `VocabProperty` or the object
/// of a `JsonProperty` answer 400 `BadRequestData` naming the zone
/// Clause: 4.5.19, 6.19.3.1
/// Recorded: Andromeda extension, not v1.9.1: the temporal binding defines neither `aggrGroupBy` nor the
/// `groupedValues` format; the `temporal_aggregation_grouping` extension adds them. A group is the member of a JSON object,
/// so one text names it, and two values that read alike under the request context cannot be aggregated together once they
/// are read
#[gtest]
#[tokio::test]
async fn a_ext_agg_0016_a_value_that_is_not_one_text_names_no_group() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    for (number, zone) in (1..).zip([
        r#""type": "GeoProperty", "value": {"type": "Point", "coordinates": [1, 2]}"#,
        r#""type": "Property", "value": {"a": 1}"#,
        r#""type": "Property", "value": [1, 2]"#,
        r#""type": "ListProperty", "valueList": [1, 2]"#,
        r#""type": "LanguageProperty", "languageMap": {"en": "north"}"#,
        r#""type": "Relationship", "object": ["urn:ngsi-ld:Zone:1", "urn:ngsi-ld:Zone:2"]"#,
        r#""type": "VocabProperty", "vocab": ["north", "south"]"#,
        r#""type": "JsonProperty", "json": {"a": 1}"#,
    ]) {
        let room = Room::of(&namespace, number)?;
        let evolution = format!(
            r#"{{"id": "{}", "type": "{}",
                "speed": [{{"type": "Property", "value": 20, "observedAt": "2024-01-01T08:30:00Z"}}],
                "zone": [{{{zone}, "observedAt": "2024-01-01T08:00:00Z"}}]}}"#,
            room.id, room.entity_type
        );
        let created = raw_temporal::create(&broker, &evolution).await?;
        expect_that!(
            created.status(),
            eq(StatusCode::CREATED),
            "{zone}: the body of the answer is {:?}",
            created.body()
        );
        let grouping = [
            ("timerel", "after"),
            ("timeAt", "2024-01-01T00:00:00Z"),
            ("attrs", "speed"),
            ("format", "groupedValues"),
            ("aggrMethods", "avg"),
            ("aggrGroupBy", "zone"),
        ];
        for (answer, answered) in room.read(&broker, &grouping).await? {
            expect_that!(answer.status(), eq(StatusCode::BAD_REQUEST), "{answered}: {zone}");
            expect_that!(
                answer.body(),
                json_equals("$.type", "https://uri.etsi.org/ngsi-ld/errors/BadRequestData"),
                "{answered}: {zone}"
            );
            expect_that!(answer.body(), json_contains_text("$.detail", "zone"), "{answered}: {zone}");
        }
    }
    Ok(())
}
