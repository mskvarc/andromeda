//! A capture reads a source to the end of the window where it pays no heed to `offset`.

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
use http::{HeaderValue, Method};
use ngsi_ld::{
    http::headers::Accept,
    query::temporal_query::TemporalQuery,
    snapshot::{ExecutionStatus, QueryDocument, SettledStatus, Snapshot, SnapshotId},
};
use std::num::NonZeroU64;

/// Pins: a source holds Rooms 1 and 2, disregards `offset` and names no next page. It answers the window with a 206 that
/// ends at 09:00 and the rest of it with a 200. A Snapshot of a temporal query holds the temperatures of both answers and
/// no problem, and asks the source three times: for the window, for the next offset and for the rest. So it does with
/// `lastN`, where the first answer runs backwards, and where the first answer holds no Room. The source is then asked once
/// more, for the Scopes of both Rooms over the whole window
/// Clause: 5.16.1.4, 5.5.9.1, 5.5.9.2, 4.18, 6.3.10
/// Recorded: a page without a pointer to a next one is the last, and a source needn't read `offset`, so one that answers
/// it with the same page has given its whole page and has not failed
#[gtest]
#[tokio::test]
async fn n_snp_cre_9560_a_source_that_disregards_offset_is_read_to_the_end_of_the_window() -> Result<()> {
    let broker = broker::front()?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let last_five = window.clone().with_last_n(NonZeroU64::new(5).or_fail()?);
    let forwards = "DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*";
    let backwards = "DateTime 2026-11-06T20:00:00Z-2026-11-06T09:00:00Z/5";
    let (morning, evening) = (&[8][..], &[20][..]);
    let late_scopes = SourceRequest::new(Method::GET, path).query("lastN", "1");
    for (label, query, range, opening, first, rest, held, late) in [
        ("forwards", &window, forwards, "timeAt", morning, evening, vec![8, 20], 0),
        ("backwards", &last_five, backwards, "endTimeAt", evening, morning, vec![8, 20], 0),
        ("nothing before the cut", &window, forwards, "timeAt", &[], evening, vec![20], 1),
    ] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
        let evolutions = |hours: &[u32]| {
            let readings: Vec<Reading> = hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour), *hour)).collect();
            let answering = rooms.iter().filter(|_| !readings.is_empty());
            answering.map(|room| room.evolution(&readings)).collect::<Result<Vec<_>>>()
        };
        let asked = |priority| SourceRequest::new(Method::GET, path).priority(priority);
        for (request, answer) in [
            (late_scopes.clone().priority(1), source_answer::temporal_entities(&evolutions(evening)?)),
            (
                asked(1).query_containing(opening, "2026-11-06T09"),
                source_answer::temporal_entities(&evolutions(rest)?),
            ),
            (
                asked(2),
                source_answer::partial_temporal_entities(&evolutions(first)?, HeaderValue::from_static(range)),
            ),
        ] {
            source.answer_when(request, answer).await?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let room_type = &rooms[0].entity_type;
        let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
        let snapshot = Snapshot::builder()
            .id(snapshot_id.clone())
            .temporal_query(QueryDocument::temporal_builder(query.clone()).entities([room_type.as_str()]).build()?)
            .build()?;
        broker.snapshots().create(&snapshot).send().await?;
        let detail = await_query_result(&broker, &snapshot_id, SettledStatus::Success, SnapshotQuery::Temporal(0)).await?;
        expect_that!(detail.result_status, eq(ExecutionStatus::Success), "{label}");
        expect_that!(detail.problem_details, none(), "{label}");
        let reader = broker.with_accept(Accept::any());
        let captured = values(reader.on_snapshot(&snapshot_id).temporal(), room_type, "temperature", window.clone()).await?;
        expect_that!(captured, eq(&rooms.map(|room| (room.id, held.clone()))), "{label}");
        expect_that!(source.received_matching(&late_scopes).await?, len(eq(late)), "{label}");
        expect_that!(source.received_on(Method::GET, path).await?, len(eq(3 + late)), "{label}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
