//! A source counts what it aggregated where its latest instances do not say which instance ends it.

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

/// Pins: over a source answering the temperature and humidity averages of a Room over the period from 00:00 to 17:00,
/// Query Temporal Evolution as `aggregatedValues` avg under `splitEntities` with attrs=temperature ends the period at 12:00 after two
/// requests, for the aggregates and the latest instances, when the latest temperature the source holds is of 12:00, and
/// after a third, for the totalCount of the temperature alone, when it answers its latest instances 206 or a deletion as
/// the latest temperature. A source that answers the latest instances 503 is not asked again and ends it at 17:00
/// Clause: 4.5.19.1, 5.7.4.4, 6.3.10, 4.5.7
/// Recorded: a deletion carries no value, so no aggregate holds it and the instance before it is the last one, which only
/// the source can tell. Its own period stands where it doesn't
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7534_a_source_says_where_a_period_ends_when_its_latest_instances_do_not() -> Result<()> {
    let observed = r#"{"type": "Property", "value": 22, "observedAt": "2026-11-06T12:00:00Z"}"#;
    let deleted = r#"{"type": "Property", "value": "urn:ngsi-ld:null", "observedAt": "2026-11-06T15:00:00Z", "deletedAt": "2026-11-06T15:00:00Z"}"#;
    for (status, latest, end, requests) in [
        (StatusCode::OK, observed, "2026-11-06T12:00:00Z", 2),
        (StatusCode::PARTIAL_CONTENT, observed, "2026-11-06T12:00:00Z", 3),
        (StatusCode::SERVICE_UNAVAILABLE, observed, "2026-11-06T17:00:00Z", 2),
        (StatusCode::OK, deleted, "2026-11-06T12:00:00Z", 3),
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
        let aggregated = |attributes: &[(&str, u32, u32)], end: &str| {
            let attributes = attributes.iter().map(|(attribute, average, count)| {
                format!(
                    r#", "{attribute}": {{"type": "Property",
                        "avg": [[{average}, "2026-11-06T00:00:00Z", "{end}"]],
                        "totalCount": [[{count}, "2026-11-06T00:00:00Z", "{end}"]]}}"#
                )
            });
            format!(r#"[{{"id": "{}", "type": "{}"{}}}]"#, room.id, room.entity_type, attributes.collect::<String>())
        };
        // The answer to the query leaves the humidity out, so the period of the source is not the one of what is shown.
        let aggregates = aggregated(&[("temperature", 21, 2), ("humidity", 40, 1)], "2026-11-06T17:00:00Z");
        let counted = aggregated(&[("temperature", 21, 2)], "2026-11-06T12:00:00Z");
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
        let counting = request()
            .query("format", "aggregatedValues")
            .query("aggrMethods", "totalCount")
            .query("attrs", "temperature");
        source.answer_when(counting.priority(1), json(StatusCode::OK, &counted)).await?;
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
        expect_that!(source.received_on(Method::GET, SOURCE_PATH).await?, len(eq(requests)), "{status} {latest}");
    }
    Ok(())
}
