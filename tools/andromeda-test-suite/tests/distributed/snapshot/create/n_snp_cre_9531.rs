//! A capture stores a Scope event this broker and a source recorded once, though the source leaves the entity out of its
//! first page.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::{Reading, Room},
    scoped_rooms::{ScopeEvent::Set, expect_scopes, hold_scoped, scoped_evolution},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: broker A and a source recorded the Scope /a of Room 1 at 06:00 and of Room 2 at 15:00, broker A with a
/// temperature at 08:00 and the source with one at 20:00. The source answers a temperature of Room 3 at 09:00 with a 206
/// cut there, which names neither Room 1 nor Room 2, and those past it. A Snapshot with one temporal query without
/// `lastN`, from 00:00 and from 07:00, holds /a once for each of them, with the time it was set
/// Clause: 5.16.1.4, 5.7.4.4, 4.5.6, 4.18, 6.3.10
/// Recorded: clause 4.5.6 gives a Scope no `instanceId`, so one several holders recorded is told by its value and the time
/// it was set
#[gtest]
#[tokio::test]
async fn n_snp_cre_9531_a_scope_a_source_answers_on_a_later_page_is_stored_once() -> Result<()> {
    let broker = broker::front()?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    for opening in ["2026-11-06T00:00:00Z", "2026-11-06T07:00:00Z"] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let scoped = [(Room::of(&namespace, 1)?, [Set("/a", 6)]), (Room::of(&namespace, 2)?, [Set("/a", 15)])];
        for (room, events) in &scoped {
            hold_scoped(room, &broker, events, &[8]).await?;
        }
        let first = [Room::of(&namespace, 3)?.evolution(&[Reading::new("temperature", 9, 9)])?];
        let rest = scoped
            .iter()
            .map(|(room, events)| scoped_evolution(room, events, &[20]))
            .collect::<Result<Vec<_>>>()?;
        let cut = HeaderValue::from_static("DateTime 2026-11-06T09:00:00Z-2026-11-06T09:00:00Z/*");
        let resumed = SourceRequest::new(Method::GET, path).query_containing("timeAt", "2026-11-06T09:");
        source.answer_when(resumed.clone().priority(1), source_answer::temporal_entities(&rest)).await?;
        source
            .answer_when(
                SourceRequest::new(Method::GET, path).priority(2),
                source_answer::partial_temporal_entities(&first, cut),
            )
            .await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let window = TemporalQuery::after(opening.parse()?);
        let room_type = &scoped[0].0.entity_type;
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(window.clone()).entities([room_type.as_str()]).build()?],
        )
        .await?;
        let reader = broker.with_accept(Accept::any());
        let answer = reader.on_snapshot(&snapshot_id).temporal().query(window).entity_type(room_type).send().await?;
        expect_that!(answer.items(), len(eq(3)), "from {opening}");
        for ((room, events), stored) in scoped.iter().zip(answer.items()) {
            expect_that!(stored.id, eq(&room.id), "from {opening}");
            expect_scopes(stored, events)?;
        }
        expect_that!(source.received_matching(&resumed).await?, len(eq(1)), "from {opening}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
