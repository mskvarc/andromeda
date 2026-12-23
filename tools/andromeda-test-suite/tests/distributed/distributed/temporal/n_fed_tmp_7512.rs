//! An entity whose attribute lies past the cut of a source's page is on the page a split query answers.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::Room,
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source answering the first page of its window 206 with the humidity of Rooms 1 and 2, and the rest of it
/// from 08:00 on with a temperature of 21 for Room 1 and a humidity for Room 2, Query Temporal Evolution under
/// `splitEntities` with attrs=temperature answers 206 with Room 1 alone, its temperature without a value, as
/// `aggregatedValues` avg and as `temporalValues`, whose `Content-Range` ends before 08:00; from 08:00 on it answers Room 1
/// with the 21
/// Clause: 6.3.10, 5.7.4.4, 5.7.4.3
/// Recorded: step S1 selects an entity by an instance of the window, and clause 6.3.10 gives a partial answer no place for
/// an Attribute without an instance on its page, so the source is asked for the rest of what it holds of the two Rooms
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7512_an_entity_whose_attribute_lies_past_the_cut_of_a_source_is_on_the_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let (warm, humid) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    let pair = |first: &str, second: &str| {
        format!(
            r#"[{{"id": "{}", "type": "{}", {first}}}, {{"id": "{}", "type": "{}", {second}}}]"#,
            warm.id, warm.entity_type, humid.id, humid.entity_type
        )
    };
    let reading = |attribute: &str, value: u32, hour: &str| {
        format!(r#""{attribute}": [{{"type": "Property", "value": {value}, "observedAt": "2026-11-06T{hour}:00:00Z"}}]"#)
    };
    let average = r#""humidity": {"type": "Property", "avg": [[40, "2026-11-06T07:00:00Z", "2026-11-06T08:00:00Z"]],
        "totalCount": [[1, "2026-11-06T07:00:00Z", "2026-11-06T08:00:00Z"]]}"#;
    let json = |status, body: &str| source_answer::text(status, HeaderValue::from_static("application/json"), body);
    let partial = |body: &str| json(StatusCode::PARTIAL_CONTENT, body).insert_header(CONTENT_RANGE, "DateTime 2026-11-06T00:00:00Z-2026-11-06T08:00:00Z/*");
    let humidity = reading("humidity", 40, "08");
    for (request, answer) in [
        (
            SourceRequest::new(Method::GET, SOURCE_PATH).query("timeAt", "2026-11-06T08:00:00Z").priority(1),
            json(StatusCode::OK, &pair(&reading("temperature", 21, "10"), &reading("humidity", 41, "10"))),
        ),
        (
            SourceRequest::new(Method::GET, SOURCE_PATH).query("format", "aggregatedValues").priority(2),
            partial(&pair(average, average)),
        ),
        (SourceRequest::new(Method::GET, SOURCE_PATH).priority(3), partial(&pair(&humidity, &humidity))),
    ] {
        source.answer_when(request, answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let selecting = |opening| {
        [
            ("type", warm.entity_type.as_str()),
            ("attrs", "temperature"),
            ("splitEntities", "true"),
            ("timerel", "after"),
            ("timeAt", opening),
        ]
    };
    let values = [("format", "temporalValues")];
    let averages = [("format", "aggregatedValues"), ("aggrMethods", "avg"), ("aggrPeriodDuration", "PT1H")];
    for (representation, member) in [(values.as_slice(), "values"), (averages.as_slice(), "avg")] {
        let answer = raw_temporal::query(&broker, &[&selecting("2026-11-06T00:00:00Z"), representation].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::PARTIAL_CONTENT), "{member}");
        expect_that!(answer.body(), json_count("$", 1), "{member}");
        expect_that!(answer.body(), json_equals("$[0].id", warm.id.to_string()), "{member}");
        expect_that!(answer.body(), json_count(&format!("$[0].temperature.{member}"), 0), "{member}");
        if member == "values" {
            expect_that!(
                answer.headers().get(CONTENT_RANGE),
                some(eq("DateTime 2026-11-06T00:00:00Z-2026-11-06T07:59:59.999999Z/*"))
            );
        }
    }
    let rest = raw_temporal::query(&broker, &[&selecting("2026-11-06T08:00:00Z"), values.as_slice()].concat()).await?;
    expect_that!(rest.status(), eq(StatusCode::OK));
    expect_that!(rest.body(), json_count("$", 1));
    expect_that!(rest.body(), json_equals("$[0].temperature.values[0][0]", 21));
    Ok(())
}
