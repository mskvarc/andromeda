//! A source asked again for the instances behind an aggregate is still told the Attributes of the query.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_query::query_values,
    namespace::Namespace,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::model::ErrorType;

/// Pins: over a Room the broker holds with temperature 10 and a source with temperature 20, the source refusing every
/// aggregated request with 400, Query Temporal Evolution as `aggregatedValues` avg with attrs=temperature and
/// datasetId=@none answers the average 15, and every request the source receives, more than one, names the temperature and
/// the `datasetId`
/// Clause: 5.7.4.4
/// Recorded: the Attributes and the filters are left out of a forwarded query under `splitEntities` alone, so a source
/// that holds whole entities never answers the history of an Attribute the query does not list
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7523_a_source_asked_for_instances_is_told_the_listed_attributes() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let room = Room::of(&namespace, 1)?;
    room.hold(&broker, &[Reading::new("temperature", 10, 8)]).await?;
    let refusal = source_answer::problem_without_detail(ErrorType::InvalidRequest, "Invalid request", Some(400));
    source
        .answer_when(
            SourceRequest::new(Method::GET, path).query("format", "aggregatedValues"),
            source_answer::problem(StatusCode::BAD_REQUEST, &refusal),
        )
        .await?;
    let held = source_answer::temporal_entities(&[room.evolution(&[Reading::new("temperature", 20, 9)])?]);
    source.answer_when(SourceRequest::new(Method::GET, path).without_query("format"), held).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", room.entity_type.as_str()),
        ("attrs", "temperature"),
        ("datasetId", "@none"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg"),
    ]);
    let answer = raw_temporal::query(&broker, &selecting).await?;
    expect_that!(answer.status(), eq(StatusCode::OK));
    expect_that!(answer.body(), json_equals("$[0].temperature.avg[0][0]", 15));
    let received = source.received_on(Method::GET, path).await?;
    expect_that!(received, len(gt(1)));
    for request in &received {
        expect_that!(query_values(request, "attrs"), elements_are![eq("temperature")], "{}", request.url);
        expect_that!(query_values(request, "datasetId"), elements_are![eq("@none")], "{}", request.url);
    }
    Ok(())
}
