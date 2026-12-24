//! A retrieval takes nothing of another Entity a Context Source answers it with.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};

/// Pins: a source answers the retrieval of Rooms 1 and 2 with Room 3, which has a pressure at 08:00, the one of Room 1 with
/// 206 up to 08:30. Broker A holds Room 1 with a temperature at 09:00 and none of Room 2. Retrieve Temporal Evolution answers Room 1 with its temperature alone
/// and Room 2 with 404, normalized and as `aggregatedValues`, each with a warning that names the source
/// Clause: 5.7.3.4, 6.3.17
/// Recorded: "remote Attribute data for the Entity is received. The result is then merged together with S1", and Room 3 is
/// another Entity, so where its history stops says nothing of Room 1. A response whose payload can't be used is reported
/// with the warning 111
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7693_a_source_that_answers_another_entity_gives_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let [held, unheld, other] = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    held.hold(&broker, &[Reading::new("temperature", 21, 9)]).await?;
    let history = format!(
        r#"{{"id": "{}", "type": "{}", "pressure": [{{"type": "Property", "value": 5, "observedAt": "2026-11-06T08:00:00Z"}}]}}"#,
        other.id, other.entity_type
    );
    let whole = source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &history);
    let partial = source_answer::text(StatusCode::PARTIAL_CONTENT, HeaderValue::from_static("application/json"), &history)
        .insert_header(CONTENT_RANGE, "DateTime 2026-11-06T00:00:00Z-2026-11-06T08:30:00Z/*");
    for (room, answer) in [(&held, partial), (&unheld, whole)] {
        let retrieval = SourceRequest::new(Method::GET, &format!("/a/ngsi-ld/v1/temporal/entities/{}", room.id));
        source.answer_when(retrieval, answer).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let registration = namespace.registration_id(1)?;
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration);
    let window = [("timerel", "after"), ("timeAt", "2026-11-06T00:00:00Z")];
    let counting = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
    for (form, member, held_here) in [(&[][..], "$.temperature[0].value", 21), (&counting, "$.temperature.totalCount[0][0]", 1)] {
        let asking = [&window[..], form].concat();
        for (room, status) in [(&held, StatusCode::OK), (&unheld, StatusCode::NOT_FOUND)] {
            let answer = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
            expect_that!(answer.status(), eq(status), "{form:?}");
            expect_that!(answer.body(), json_absent("$.pressure"), "{form:?}");
            let warnings: Vec<&str> = answer
                .headers()
                .get_all("NGSILD-Warning")
                .iter()
                .filter_map(|warning| warning.to_str().ok())
                .collect();
            expect_that!(
                warnings,
                contains(all!(starts_with("111 "), contains_substring(registration.as_str()))),
                "{form:?}"
            );
            if status == StatusCode::OK {
                expect_that!(answer.body(), json_equals("$.id", room.id.to_string()), "{form:?}");
                expect_that!(answer.body(), json_equals(member, held_here), "{form:?}");
            }
        }
    }
    Ok(())
}
