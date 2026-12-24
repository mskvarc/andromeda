//! A capture over a source that answers the same page to every offset settles and names the source.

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
};
use googletest::prelude::*;
use http::{HeaderValue, Method, StatusCode, header::CONTENT_RANGE};
use ngsi_ld::{
    http::headers::Accept,
    model::Lossless,
    query::temporal_query::TemporalQuery,
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};
use std::slice;

/// Pins: broker A holds Room 3, and a source answers 206 with the same Rooms whatever the offset and the window. Whether it
/// has two Rooms or one, a Snapshot of a temporal query asks it for two pages of the window and two of the rest, and
/// nothing more. It ends in success holding Room 3 and those of the source, and its execution details carry a
/// `BadGateway` problem without a `status` whose detail names the registration
/// Clause: 5.16.1.4, 5.5.9.1, 5.5.9.2, 6.3.10, 6.3.17
/// Recorded: "all pages are to be retrieved completely", and a page that brings nothing new ends them, as it ends the
/// walk of a live query. A source needn't read `offset`, so only the rest of the window, answered as the window was,
/// shows that it fails to page. It is then reported as any failed source is
#[gtest]
#[tokio::test]
async fn n_snp_cre_9507_a_source_that_repeats_a_page_ends_its_pages_and_is_named() -> Result<()> {
    let broker = broker::front()?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    for count in [1, 2] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let reading = Reading::new("temperature", 21, 8);
        let here = Room::of(&namespace, 3)?;
        here.hold(&broker, slice::from_ref(&reading)).await?;
        let rooms = (1..=count).map(|number| Room::of(&namespace, number)).collect::<Result<Vec<_>>>()?;
        let held = rooms
            .iter()
            .map(|room| Ok(room.evolution(slice::from_ref(&reading))?.render(Lossless::Normalized).to_string()))
            .collect::<Result<Vec<String>>>()?;
        let partial = source_answer::text(
            StatusCode::PARTIAL_CONTENT,
            HeaderValue::from_static("application/json"),
            &format!("[{}]", held.join(",")),
        )
        .insert_header(CONTENT_RANGE, "DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*");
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
        let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
        let snapshot = Snapshot::builder()
            .id(snapshot_id.clone())
            .temporal_query(QueryDocument::temporal_builder(window.clone()).entities([here.entity_type.as_str()]).build()?)
            .build()?;
        broker.snapshots().create(&snapshot).send().await?;
        let detail = await_query_result(&broker, &snapshot_id, SettledStatus::Success, SnapshotQuery::Temporal(0)).await?;
        expect_that!(detail.result_status, eq(ExecutionStatus::Success), "{count}");
        let problem = detail.problem_details.or_fail()?;
        expect_that!(
            problem.error_type.as_ref().map(ToString::to_string),
            some(eq("https://uri.etsi.org/ngsi-ld/errors/BadGateway"))
        );
        expect_that!(problem.status, none());
        expect_that!(problem.detail, some(contains_substring(namespace.registration_id(1)?.to_string())));
        expect_that!(source.received_on(Method::GET, path).await?, len(eq(4)), "{count}");
        let reader = broker.with_accept(Accept::any());
        let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &here.entity_type, "temperature", window).await?;
        let expected: Vec<_> = rooms.into_iter().chain([here]).map(|room| (room.id, vec![21])).collect();
        expect_that!(captured, eq(&expected), "{count}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
