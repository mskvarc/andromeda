//! A capture reads a source on for as long as its pages name a next one, however many of them hold no Entity.

use andromeda_test_suite::{
    broker,
    captured_rooms::{capture, values},
    cleanup::Cleanup,
    context_source::ContextSource,
    cursor_pages::answer_by_cursor,
    namespace::Namespace,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: a source answers temperatures up to 09:00 on five pages, the first with Room 1, three without a Room and the last
/// with Room 4, and the temperatures from there on two, the first with Room 1 alone and the last with Rooms 2, 3 and 4.
/// Each page but the last of both names the next in a `Link`, by a cursor. A Snapshot with one temporal query holds every
/// temperature of the four Rooms and asks the source for each page once. No page of the first five names Rooms 2 and 3,
/// so the source is asked once more, for the Scopes of both over the whole window beside their latest instances
/// Clause: 5.16.1.4, 5.5.9.1, 5.5.9.2, 4.18, 6.3.10
/// Recorded: a page can hold fewer Entities than were asked for, and the pointer to the next one is what says that the
/// answer goes on
#[gtest]
#[tokio::test]
async fn n_snp_cre_9542_a_capture_follows_the_pages_a_source_names_past_empty_ones() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let evolutions = |held: &[(u32, &[u32])]| {
        held.iter()
            .map(|(number, hours)| {
                let readings: Vec<Reading> = hours.iter().map(|hour| Reading::new("temperature", i64::from(*hour), *hour)).collect();
                Room::of(&namespace, *number)?.evolution(&readings)
            })
            .collect::<Result<Vec<_>>>()
    };
    let cut = HeaderValue::from_static("DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*");
    let partial = |held: &[(u32, &[u32])]| Ok(source_answer::partial_temporal_entities(&evolutions(held)?, cut.clone()));
    let whole = |held: &[(u32, &[u32])]| Ok(source_answer::temporal_entities(&evolutions(held)?));
    let first = [&[(1, &[8, 9][..])][..], &[], &[], &[], &[(4, &[7, 9])]]
        .into_iter()
        .map(partial)
        .collect::<Result<Vec<_>>>()?;
    let rest = [&[(1, &[9, 10, 11][..])][..], &[(2, &[20]), (3, &[20]), (4, &[9, 21])]]
        .into_iter()
        .map(whole)
        .collect::<Result<Vec<_>>>()?;
    let asked = |priority| SourceRequest::new(Method::GET, path).priority(priority);
    let late_scopes = SourceRequest::new(Method::GET, path).query("lastN", "1");
    source.answer_when(late_scopes.clone().priority(1), whole(&[(2, &[20]), (3, &[20])])?).await?;
    answer_by_cursor(&source, asked(2).query_containing("timeAt", "2026-11-06T09"), path, "rest", rest).await?;
    answer_by_cursor(&source, asked(3), path, "first", first).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let rooms = Room::of(&namespace, 1)?.entity_type;
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(window.clone()).entities([rooms.as_str()]).build()?],
    )
    .await?;
    let captured = values(
        broker.with_accept(Accept::any()).on_snapshot(&snapshot_id).temporal(),
        &rooms,
        "temperature",
        window,
    )
    .await?;
    let expected = [(1, vec![8, 9, 10, 11]), (2, vec![20]), (3, vec![20]), (4, vec![7, 9, 21])]
        .into_iter()
        .map(|(number, held)| Ok((Room::of(&namespace, number)?.id, held)))
        .collect::<Result<Vec<_>>>()?;
    expect_that!(captured, eq(&expected));
    expect_that!(source.received_matching(&late_scopes).await?, len(eq(1)));
    expect_that!(source.received_on(Method::GET, path).await?, len(eq(8)));
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
