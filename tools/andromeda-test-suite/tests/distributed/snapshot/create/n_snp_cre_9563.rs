//! A capture names a source that doesn't find the rest of a window it cut short.

use andromeda_test_suite::{
    broker,
    captured_rooms::values,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    snapshot_capture::{SnapshotQuery, await_query_result},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    query::temporal_query::TemporalQuery,
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: a source answers 206 with the temperature of a Room at 08:00 up to 09:00, and 404 to a request for the rest of the
/// window. A Snapshot of the temporal query ends in success holding that temperature, and its execution details carry a
/// `BadGateway` problem whose detail names the registration
/// Clause: 5.16.1.4, 6.3.10, 6.3.17
/// Recorded: a 404 contributes nothing and is no failure where the source may hold nothing, but the `Content-Range` before
/// it said that the history goes on
#[gtest]
#[tokio::test]
async fn n_snp_cre_9563_a_source_that_does_not_find_the_rest_of_its_window_is_named() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let room = Room::of(&namespace, 1)?;
    let evolution = room.evolution(&[Reading::new("temperature", 21, 8)])?;
    let request = SourceRequest::new(Method::GET, path);
    let rest = request.clone().query_containing("timeAt", "2026-11-06T09").priority(1);
    source.answer_when(rest, source_answer::status(StatusCode::NOT_FOUND)).await?;
    source
        .answer_when(request.clone().query("offset", "250").priority(2), source_answer::temporal_entities(&[]))
        .await?;
    let cut = HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*");
    source.answer_when(request, source_answer::partial_temporal_entities(&[evolution], cut)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_query(QueryDocument::temporal_builder(window.clone()).entities([room.entity_type.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    let detail = await_query_result(&broker, &snapshot_id, SettledStatus::Success, SnapshotQuery::Temporal(0)).await?;
    expect_that!(detail.result_status, eq(ExecutionStatus::Success));
    let problem = detail.problem_details.or_fail()?;
    expect_that!(
        problem.error_type.as_ref().map(ToString::to_string),
        some(eq("https://uri.etsi.org/ngsi-ld/errors/BadGateway"))
    );
    expect_that!(problem.detail, some(contains_substring(namespace.registration_id(1)?.to_string())));
    let reader = broker.with_accept(Accept::any());
    let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &room.entity_type, "temperature", window).await?;
    expect_that!(captured, eq(&vec![(room.id.clone(), vec![21])]));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
