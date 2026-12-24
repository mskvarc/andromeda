//! A language map inside the value of a Property is one distinct value whatever the order of its languages.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    namespace::Namespace,
    raw_call::call,
    room_readings::{Room, WINDOW},
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// The `@context` that makes `names` a language map and `line` a list.
const CONTEXT: &str =
    r#"{"names": {"@id": "https://example.org/names", "@container": "@language"}, "line": {"@id": "https://example.org/line", "@container": "@list"}}"#;

/// Pins: over a Room written under an @context that maps `names` to the container `@language` and `line` to the
/// container `@list`, Retrieve and Query as `aggregatedValues` answer the `distinctCount` 1 for the Properties whose
/// value holds the map en a, nl b in both orders, as a member of the value, of an object three levels down and of an
/// object in a list; and 2 for a value whose text of one language changes, for one whose en array is written as a, b
/// and as b, a, and for one whose list holds the string en a and the string nl b in both orders
/// Clause: Table 4.5.19.1-1, 5.7.3.4, 5.7.4.4, JSON-LD 1.1 sections 4.3 and 4.6.2
/// Recorded: an array in JSON-LD is unordered and a list is ordered (JSON-LD 1.1 section 4.3)
#[gtest]
#[tokio::test]
async fn n_tmp_agg_9796_a_language_map_inside_a_value_is_one_value_in_any_order() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let room = Room::of(&namespace, 1)?;
    let counted: [(&str, &[&str], i64); 6] = [
        ("member", &[r#"{"names": {"en": "a", "nl": "b"}}"#, r#"{"names": {"nl": "b", "en": "a"}}"#], 1),
        (
            "deep",
            &[
                r#"{"floor": {"doors": [{"names": {"en": "a", "nl": "b"}}, 1]}}"#,
                r#"{"floor": {"doors": [{"names": {"nl": "b", "en": "a"}}, 1]}}"#,
            ],
            1,
        ),
        (
            "listed",
            &[
                r#"{"line": [{"names": {"en": "a", "nl": "b"}}, 1]}"#,
                r#"{"line": [{"names": {"nl": "b", "en": "a"}}, 1]}"#,
            ],
            1,
        ),
        ("renamed", &[r#"{"names": {"en": "a", "nl": "b"}}"#, r#"{"names": {"nl": "c", "en": "a"}}"#], 2),
        (
            "texts",
            &[
                r#"{"names": {"en": ["a", "b"], "nl": "c"}}"#,
                r#"{"names": {"nl": "c", "en": ["a", "b"]}}"#,
                r#"{"names": {"nl": "c", "en": ["b", "a"]}}"#,
            ],
            2,
        ),
        (
            "ordered",
            &[
                r#"{"line": [{"@value": "a", "@language": "en"}, {"@value": "b", "@language": "nl"}]}"#,
                r#"{"line": [{"@value": "b", "@language": "nl"}, {"@value": "a", "@language": "en"}]}"#,
            ],
            2,
        ),
    ];
    let attributes = counted
        .iter()
        .map(|(attribute, values, _)| {
            let instances = values
                .iter()
                .zip(8..)
                .map(|(value, hour)| format!(r#"{{"type": "Property", "value": {value}, "observedAt": "2026-11-06T{hour:02}:00:00Z"}}"#))
                .collect::<Vec<_>>()
                .join(", ");
            format!(r#""{attribute}": [{instances}]"#)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let evolution = format!(
        r#"{{"@context": {CONTEXT}, "id": "{}", "type": "{}", {attributes}}}"#,
        room.id, room.entity_type
    );
    let created = call(
        &broker,
        Method::POST,
        "temporal/entities",
        &[("Content-Type", "application/ld+json")],
        Some(&evolution),
    )
    .await?;
    expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
    let mut counting = WINDOW.to_vec();
    counting.extend([("format", "aggregatedValues"), ("aggrMethods", "distinctCount")]);
    for (answer, answered) in room.read(&broker, &counting).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        for (attribute, _, distinct) in counted {
            expect_that!(
                answer.body(),
                json_equals(&format!("{answered}.{attribute}.distinctCount[0][0]"), distinct),
                "{answered}.{attribute}"
            );
        }
    }
    Ok(())
}
