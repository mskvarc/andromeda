//! A deviation without a value over one reading does not make the broker gather the readings.

use andromeda_test_suite::{
    body_json::{json_absent, json_count},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use std::slice;

/// Pins: over a source holding one temperature of a Room, whose aggregates hold no stddev and a sumsq of 25, Retrieve and
/// Query as `aggregatedValues` stddev under pick=id,type,temperature answer the temperature with no stddev and without a
/// sumsq, and the source is not asked for the instances of the window
/// Clause: 5.7.3.4, 5.7.4.4, Table 4.5.19.1-1
/// Recorded: the broker asks for the sumsq beside a stddev, since the tables define both for the same data types and a
/// single reading has a sumsq: a stddev without one tells a value the method is not defined for
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7516_a_deviation_without_a_value_does_not_make_the_broker_gather_the_readings() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let room = Room::of(&namespace, 1)?;
    let query_path = "/a/ngsi-ld/v1/temporal/entities";
    let retrieval_path = format!("{query_path}/{}", room.id);
    let aggregates = format!(
        r#"{{"id": "{}", "type": "{}", "temperature": {{"type": "Property", "stddev": [],
            "sumsq": [[25, "2026-11-06T00:00:00Z", "2026-11-06T08:00:00Z"]],
            "totalCount": [[1, "2026-11-06T00:00:00Z", "2026-11-06T08:00:00Z"]]}}}}"#,
        room.id, room.entity_type
    );
    let reading = room.evolution(&[Reading::new("temperature", 5, 8)])?;
    for (path, aggregated, instances) in [
        (retrieval_path.as_str(), aggregates.clone(), source_answer::temporal_entity(&reading)),
        (
            query_path,
            format!("[{aggregates}]"),
            source_answer::temporal_entities(slice::from_ref(&reading)),
        ),
    ] {
        let asked = SourceRequest::new(Method::GET, path).query("format", "aggregatedValues").priority(1);
        let answer = source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &aggregated);
        source.answer_when(asked, answer).await?;
        source.answer(Method::GET, path, instances).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut deviating = WINDOW.to_vec();
    deviating.extend([("pick", "id,type,temperature"), ("format", "aggregatedValues"), ("aggrMethods", "stddev")]);
    for (answer, answered) in room.read(&broker, &deviating).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered}");
        expect_that!(answer.body(), json_count(&format!("{answered}.temperature.stddev"), 0), "{answered}");
        expect_that!(answer.body(), json_absent(&format!("{answered}.temperature.sumsq")), "{answered}");
    }
    for path in [retrieval_path.as_str(), query_path] {
        let whole = SourceRequest::new(Method::GET, path).without_query("format").without_query("lastN");
        expect_that!(source.received_matching(&whole).await?, is_empty(), "at {path}");
    }
    Ok(())
}
