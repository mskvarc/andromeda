//! A languageMap is one distinct value whatever the order of its languages.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Room, WINDOW},
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room whose name is the languageMap en a, nl b, written once in each order, and whose title is one of en
/// a, b, nl c, written in each order and once with its en array as b, a, Retrieve and Query as `aggregatedValues` answer
/// the `distinctCount` 1 for the name and 2 for the title
/// Clause: Table 4.5.19.1-1, 4.5.18.2, 5.7.3.4, 5.7.4.4
/// Recorded: a JSON Object is an unordered collection of members, and an array an ordered sequence (IETF RFC 8259
/// section 1)
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9073_a_language_map_is_one_value_in_any_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let instances = |maps: &[&str]| {
        maps.iter()
            .zip(8..)
            .map(|(map, hour)| format!(r#"{{"type": "LanguageProperty", "languageMap": {map}, "observedAt": "2026-11-06T{hour:02}:00:00Z"}}"#))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let evolution = format!(
        r#"{{"id": "{}", "type": "{}", "name": [{}], "title": [{}]}}"#,
        room.id,
        room.entity_type,
        instances(&[r#"{"en": "a", "nl": "b"}"#, r#"{"nl": "b", "en": "a"}"#]),
        instances(&[
            r#"{"en": ["a", "b"], "nl": "c"}"#,
            r#"{"nl": "c", "en": ["a", "b"]}"#,
            r#"{"en": ["b", "a"], "nl": "c"}"#
        ]),
    );
    let created = raw_temporal::create(&broker, &evolution).await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let mut counting = WINDOW.to_vec();
    counting.extend([("format", "aggregatedValues"), ("aggrMethods", "distinctCount")]);
    for (answer, answered) in room.read(&broker, &counting).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        for (attribute, distinct) in [("name", 1), ("title", 2)] {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.{attribute}.distinctCount[0][0]"), distinct),
                "{answered}.{attribute}"
            );
        }
    }
    Ok(())
}
