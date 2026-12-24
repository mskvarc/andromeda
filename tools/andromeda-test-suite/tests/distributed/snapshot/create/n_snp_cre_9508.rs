//! A capture over a source that only answers empty partial pages settles with what the others hold.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    identity_matcher::has_id,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    snapshot_capture::{SnapshotQuery, await_query_result},
    source_answer,
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::{
    http::headers::Accept,
    query::temporal_query::{self, TemporalQuery},
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};

/// Pins: a Snapshot whose one temporal query reaches a Room this broker holds and a source answering 206 with no entity
/// whatever the offset and the window asks the source for two pages of the window and two of the rest, and nothing more.
/// It ends in success holding the Room, and its execution details carry a `BadGateway` problem whose detail names the
/// registration
/// Clause: 5.16.1.4, 5.5.9.2, 6.3.10, 6.3.17
/// Recorded: a partial answer promises more than it holds, and one that never holds anything is a failed source, which
/// leaves the results of the others standing
#[gtest]
#[tokio::test]
async fn n_snp_cre_9508_a_source_that_only_answers_empty_partial_pages_is_named() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let room = Room::of(&namespace, 1)?;
    room.hold(&broker, &[Reading::new("temperature", 21, 9)]).await?;
    let partial = source_answer::text(StatusCode::PARTIAL_CONTENT, HeaderValue::from_static("application/json"), "[]")
        .insert_header(CONTENT_RANGE, "DateTime 2026-11-06T00:00:00Z-2026-11-06T08:00:00Z/*");
    source.answer(Method::GET, path, partial).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_query(
            QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
                .entities([room.entity_type.as_str()])
                .build()?,
        )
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
    expect_that!(source.received_on(Method::GET, path).await?, len(eq(4)));
    let captured = broker
        .with_accept(Accept::any())
        .on_snapshot(&snapshot_id)
        .temporal()
        .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .entity_type(&room.entity_type)
        .send()
        .await?;
    expect_that!(captured.items(), elements_are![has_id(&room.id)]);
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
