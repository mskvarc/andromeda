//! A source's own whole-range period stands where its latest instances do not say which instance ends it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};

/// The path the source answers at.
const SOURCE_PATH: &str = "/a/ngsi-ld/v1/temporal/entities";

/// Pins: over a source answering the temperature average of a Room over the period from 00:00 to 17:00, Query Temporal
/// Evolution as `aggregatedValues` avg under `splitEntities` with attrs=temperature ends the period at 12:00 when the latest
/// temperature the source holds is of 12:00, and at 17:00 when it answers its latest instances 206, answers 503 or answers
/// a deletion as the latest temperature, each time after the two requests for the aggregates and the latest instances
/// Clause: 4.5.19.1, 5.7.4.4, 6.3.10, 4.5.7
/// Recorded: a deletion carries no value, so no aggregate holds it and the instance before it is the last one
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7534_a_period_keeps_its_end_where_the_latest_instances_do_not_name_another() -> Result<()> {
    let observed = r#"{"type": "Property", "value": 22, "observedAt": "2026-11-06T12:00:00Z"}"#;
    let deleted = r#"{"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2026-11-06T15:00:00Z", "deletedAt": "2026-11-06T15:00:00Z"}"#;
    for (status, latest, end) in [
        (StatusCode::OK, observed, "2026-11-06T12:00:00Z"),
        (StatusCode::PARTIAL_CONTENT, observed, "2026-11-06T17:00:00Z"),
        (StatusCode::SERVICE_UNAVAILABLE, observed, "2026-11-06T17:00:00Z"),
        (StatusCode::OK, deleted, "2026-11-06T17:00:00Z"),
    ] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let room = Room::of(&namespace, 1)?;
        let holding = |temperature: &str| {
            format!(
                r#"[{{"id": "{}", "type": "{}", "temperature": {temperature},
                    "humidity": [{{"type": "Property", "value": 40, "observedAt": "2026-11-06T17:00:00Z"}}]}}]"#,
                room.id, room.entity_type
            )
        };
        let json = |status, body: &str| source_answer::text(status, HeaderValue::from_static("application/json"), body);
        let aggregates = format!(
            r#"[{{"id": "{}", "type": "{}", "temperature": {{"type": "Property",
                "avg": [[21, "2026-11-06T00:00:00Z", "2026-11-06T17:00:00Z"]],
                "totalCount": [[2, "2026-11-06T00:00:00Z", "2026-11-06T17:00:00Z"]]}}}}]"#,
            room.id, room.entity_type
        );
        let answer = json(status, &holding(&format!("[{latest}]")));
        let answer = if status == StatusCode::PARTIAL_CONTENT {
            answer.insert_header(CONTENT_RANGE, "DateTime 2026-11-06T18:00:00Z-2026-11-06T12:00:00Z/*")
        } else {
            answer
        };
        let request = || SourceRequest::new(Method::GET, SOURCE_PATH);
        source
            .answer_when(request().query("format", "aggregatedValues"), json(StatusCode::OK, &aggregates))
            .await?;
        source.answer_when(request().without_query("format"), answer).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let mut asking = WINDOW.to_vec();
        asking.extend([
            ("type", room.entity_type.as_str()),
            ("attrs", "temperature"),
            ("splitEntities", "true"),
            ("format", "aggregatedValues"),
            ("aggrMethods", "avg"),
        ]);
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{status} {latest}");
        expect_that!(answer.body(), json_count("$", 1), "{status} {latest}");
        expect_that!(answer.body(), json_equals("$[0].temperature.avg[0][0]", 21), "{status} {latest}");
        expect_that!(answer.body(), json_equals("$[0].temperature.avg[0][2]", end), "{status} {latest}");
        expect_that!(source.received_on(Method::GET, SOURCE_PATH).await?, len(eq(2)), "{status} {latest}");
    }
    Ok(())
}
