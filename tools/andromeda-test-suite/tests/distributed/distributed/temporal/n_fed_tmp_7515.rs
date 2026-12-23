//! A source that answered its aggregates is not asked for its latest instances because another refused.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    raw_temporal,
    room_readings::WINDOW,
    shared_ponds::{depth_at, ponds_at},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::model::ErrorType;

/// Pins: over a source answering its aggregates and one refusing them 400, Query Temporal Evolution of Entities as
/// `aggregatedValues` avg answers the average of each source's Pond, the refusing source is asked for its latest
/// instances, and the other one is not
/// Clause: 5.7.4.4, 4.5.19
/// Recorded: the broker aggregates what a source refuses to, and finds which entities those are by asking for one
/// instance of each
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7515_a_source_that_answered_its_aggregates_is_not_asked_again_for_another() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let pond_type = namespace.entity_type("Pond")?;
    let (first_id, second_id) = (namespace.urn("Pond", 1)?, namespace.urn("Pond", 2)?);
    let path = |prefix: &str| format!("/{prefix}/ngsi-ld/v1/temporal/entities");
    let average = format!(
        r#"[{{"id": "{first_id}", "type": "{pond_type}", "depth": {{"type": "Property",
            "avg": [[5, "2026-11-06T00:00:00Z", "2026-11-06T08:00:00Z"]]}}}}]"#
    );
    let refusal = source_answer::problem_without_detail(ErrorType::InvalidRequest, "Invalid request", Some(400));
    let aggregated = |prefix| SourceRequest::new(Method::GET, &path(prefix)).query("format", "aggregatedValues").priority(1);
    source
        .answer_when(
            aggregated("a"),
            source_answer::text(StatusCode::OK, HeaderValue::from_static("application/json"), &average),
        )
        .await?;
    source
        .answer_when(aggregated("b"), source_answer::problem(StatusCode::BAD_REQUEST, &refusal))
        .await?;
    for (prefix, id, depth) in [("a", &first_id, 5), ("b", &second_id, 7)] {
        let instances = source_answer::temporal_entities(&[depth_at(id, &[&pond_type], 0, depth)?]);
        source.answer(Method::GET, &path(prefix), instances).await?;
    }
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id(1)?)
        .registration(&namespace.registration_id(2)?);
    for (number, prefix) in [(1, "a"), (2, "b")] {
        let registration = ponds_at(&namespace, number, &pond_type, source.endpoint(prefix)?)?;
        broker.registrations().register(&registration).send().await?;
    }
    let mut averaging = WINDOW.to_vec();
    averaging.extend([("type", pond_type.as_str()), ("format", "aggregatedValues"), ("aggrMethods", "avg")]);
    let answer = raw_temporal::query(&broker, &averaging).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(answer.body(), json_count("$", 2));
    expect_that!(answer.body(), json_equals("$[0].depth.avg[0][0]", 5));
    expect_that!(answer.body(), json_equals("$[1].depth.avg[0][0]", 7));
    for (prefix, asked) in [("a", 0), ("b", 1)] {
        let latest = SourceRequest::new(Method::GET, &path(prefix)).query("lastN", 1);
        expect_that!(source.received_matching(&latest).await?, len(eq(asked)), "at {prefix}");
    }
    Ok(())
}
