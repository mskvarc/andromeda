//! An Entity a source leaves out of its first page keeps every Scope it was in.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, expect_scopes, scoped_evolution},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};
use std::num::NonZeroU64;

/// Pins: a source answers a temporal query in two windows and gives the Scopes of the window it is asked. Room 2 was put in
/// /a at 06:00, in /b at 08:00 and in /c at 10:00, and its one temperature lies past 09:00, where the first answer ends. The
/// source leaves it out of that answer, and gives /b and /c with the next. With `lastN` the windows run backwards, the
/// temperature lies before 09:00, and the next answer gives /a and /b. A Snapshot of either query holds the three Scopes
/// of Room 2, and asks the source once more, for the latest instance of Room 2 over the whole window. Where the first
/// answer names Room 2 with its Scopes, the source is asked nothing more
/// Clause: 5.16.1.4, 5.7.4.4, 4.18, 6.3.10
/// Recorded: a Scope is valid from the time it was set until it is removed, so each of the three was in force in the window
#[gtest]
#[tokio::test]
async fn n_snp_cre_9543_an_entity_a_source_first_answers_late_keeps_every_scope() -> Result<()> {
    let broker = broker::front()?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    let scopes = [Set("/a", 6), Set("/b", 8), Set("/c", 10)];
    let whole = TemporalQuery::after("2026-11-06T00:00:00Z".parse()?);
    let forwards = "DateTime 2026-11-06T00:00:00Z-2026-11-06T09:00:00Z/*";
    let backwards = "DateTime 2026-11-06T11:00:00Z-2026-11-06T09:00:00Z/5";
    let last_five = whole.clone().with_last_n(NonZeroU64::new(5).or_fail()?);
    for (label, query, range, opening, first, further, rest, late, asked_more) in [
        ("forwards", &whole, forwards, "timeAt", [7, 8, 9], 10, &scopes[1..], 20, 1),
        ("forwards, named", &whole, forwards, "timeAt", [7, 8, 9], 10, &scopes[1..], 20, 0),
        ("backwards", &last_five, backwards, "endTimeAt", [9, 10, 11], 7, &scopes[..2], 5, 1),
        ("backwards, named", &last_five, backwards, "endTimeAt", [9, 10, 11], 7, &scopes[..2], 5, 0),
    ] {
        let namespace = Namespace::fresh();
        let source = ContextSource::start().await?;
        let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
        let mut opened = vec![scoped_evolution(&rooms[0], &[], &first)?];
        if asked_more == 0 {
            opened.push(scoped_evolution(&rooms[1], &scopes, &[])?);
        }
        let latest = SourceRequest::new(Method::GET, path).query("lastN", "1");
        let asked = |priority| SourceRequest::new(Method::GET, path).priority(priority);
        for (request, answer) in [
            (
                latest.clone().query("id", &rooms[1].id).priority(1),
                source_answer::temporal_entities(&[scoped_evolution(&rooms[1], &scopes, &[late])?]),
            ),
            (
                asked(2).query_containing(opening, "2026-11-06T09"),
                source_answer::temporal_entities(&[scoped_evolution(&rooms[0], &[], &[further])?, scoped_evolution(&rooms[1], rest, &[late])?]),
            ),
            (
                asked(3).without_query("offset"),
                source_answer::partial_temporal_entities(&opened, HeaderValue::from_static(range)),
            ),
            (asked(4), source_answer::temporal_entities(&[])),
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
        let room_type = rooms[0].entity_type.as_str();
        let snapshot_id = capture(
            &broker,
            &namespace,
            [QueryDocument::temporal_builder(query.clone()).entities([room_type]).build()?],
        )
        .await?;
        let captured = broker
            .with_accept(Accept::any())
            .on_snapshot(&snapshot_id)
            .temporal()
            .query(whole.clone())
            .entity_type(&rooms[1].entity_type)
            .send()
            .await?;
        let room = captured.items().iter().find(|evolution| evolution.id == rooms[1].id).or_fail()?;
        expect_scopes(room, &scopes)?;
        expect_that!(source.received_matching(&latest).await?, len(eq(asked_more)), "{label}");
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
