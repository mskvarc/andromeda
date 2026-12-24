//! A capture reads a source on whose pointers to the next page lead elsewhere.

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
use http::Method;
use ngsi_ld::{
    http::headers::Accept,
    query::temporal_query::TemporalQuery,
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};
use std::slice;

/// Pins: a source answers the temperatures of five Rooms one Room a page, whatever `limit` asks for, and names the next page
/// in a `Link` that leads to another host, as a source behind a proxy does that writes its public address. A Snapshot with
/// one temporal query ends in success holding all five, with no problem in its execution details, and asks the source for
/// five pages
/// Clause: 5.16.1.4, 5.5.9.1, 6.3.10
/// Recorded: "the number of Elements retrieved per page can be lower than L", so the next page starts past as many Entities
/// as the source sent. A broker sends a forwarded request to the host of the registration alone
#[gtest]
#[tokio::test]
async fn n_snp_cre_9562_a_capture_reads_on_past_pointers_that_lead_elsewhere() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let reading = Reading::new("temperature", 21, 8);
    let rooms = (1..=5).map(|number| Room::of(&namespace, number)).collect::<Result<Vec<_>>>()?;
    for (place, room) in rooms.iter().enumerate() {
        let page = source_answer::temporal_entities(&[room.evolution(slice::from_ref(&reading))?]);
        let request = SourceRequest::new(Method::GET, path);
        let request = if place == 0 {
            request.without_query("offset")
        } else {
            request.query("offset", place.to_string())
        };
        let page = if place + 1 == rooms.len() {
            page
        } else {
            source_answer::linked_to_next(
                page,
                format!("http://public.example.org/ngsi-ld/v1/temporal/entities?offset={}", place + 1).parse()?,
            )?
        };
        source.answer_when(request, page).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let rooms_type = Room::of(&namespace, 1)?.entity_type;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_query(QueryDocument::temporal_builder(window.clone()).entities([rooms_type.as_str()]).build()?)
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    let detail = await_query_result(&broker, &snapshot_id, SettledStatus::Success, SnapshotQuery::Temporal(0)).await?;
    expect_that!(detail.result_status, eq(ExecutionStatus::Success));
    expect_that!(detail.problem_details, none());
    expect_that!(source.received_on(Method::GET, path).await?, len(eq(5)));
    let reader = broker.with_accept(Accept::any());
    let captured = values(reader.on_snapshot(&snapshot_id).temporal(), &rooms_type, "temperature", window).await?;
    let expected: Vec<_> = rooms.into_iter().map(|room| (room.id, vec![21])).collect();
    expect_that!(captured, eq(&expected));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
