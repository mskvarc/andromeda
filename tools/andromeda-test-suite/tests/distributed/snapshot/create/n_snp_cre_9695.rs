//! A capture stores the Scope held here of an Entity whose instances in the window a Context Source has.

use andromeda_test_suite::{
    broker,
    captured_rooms::capture,
    cleanup::Cleanup,
    context_source::ContextSource,
    namespace::Namespace,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, expect_scopes, hold_scoped, scoped_evolution},
    shared_averages::rooms_at,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{HeaderValue, Method};
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};

/// Pins: broker A has a temperature of Rooms 1 to 4 at 05:00, Room 1 in the Scope /b from 07:00, Room 2 in /a from 06:00,
/// Room 3 in /a from 09:00 and Room 4 in /c from 07:00. A source has Room 4 with a temperature at 09:00, and Rooms 1 to 3
/// with one at 20:00, Room 1 in /a from 06:00 and Room 2 in /b from 07:00. A Snapshot of the temporal query from 08:00
/// holds Rooms 1 and 2 in /b, Room 3 in /a and Room 4 in /c, each with the time it was set and the temperature of the
/// source, with and without `splitEntities`. It does where the source answers them all at once, and where it answers
/// Room 4 with a 206 cut at 09:00 and the others past it
/// Clause: 5.16.1.4, 5.7.4.4, 4.18, 6.3.10
/// Recorded: a Scope is valid "from the time it has been set until the time it has been explicitly removed", so the latest
/// one any holder has is in force at 08:00, whichever page of a source brings the other
#[gtest]
#[tokio::test]
async fn n_snp_cre_9695_a_capture_stores_the_scope_held_here_of_an_entity_at_a_source() -> Result<()> {
    let broker = broker::front()?;
    let path = "/a/ngsi-ld/v1/temporal/entities";
    for (cut_short, split) in [(false, false), (false, true), (true, false), (true, true)] {
        let namespace = Namespace::fresh();
        let rooms = [
            Room::of(&namespace, 1)?,
            Room::of(&namespace, 2)?,
            Room::of(&namespace, 3)?,
            Room::of(&namespace, 4)?,
        ];
        for (room, held_here) in rooms.iter().zip([Set("/b", 7), Set("/a", 6), Set("/a", 9), Set("/c", 7)]) {
            hold_scoped(room, &broker, &[held_here], &[5]).await?;
        }
        let source = ContextSource::start().await?;
        let first = scoped_evolution(&rooms[3], &[], &[9])?;
        let rest = [
            scoped_evolution(&rooms[0], &[Set("/a", 6)], &[20])?,
            scoped_evolution(&rooms[1], &[Set("/b", 7)], &[20])?,
            scoped_evolution(&rooms[2], &[], &[20])?,
        ];
        let asked = SourceRequest::new(Method::GET, path);
        if cut_short {
            let cut = HeaderValue::from_static("DateTime 2026-11-06T09:00:00Z-2026-11-06T09:00:00Z/*");
            let resumed = asked.clone().query_containing("timeAt", "2026-11-06T09:").priority(1);
            source.answer_when(resumed, source_answer::temporal_entities(&rest)).await?;
            source
                .answer_when(asked.priority(2), source_answer::partial_temporal_entities(&[first], cut))
                .await?;
        } else {
            let [one, two, three] = rest;
            source.answer_when(asked, source_answer::temporal_entities(&[one, two, three, first])).await?;
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, source.endpoint("a")?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let window = TemporalQuery::after("2026-11-06T08:00:00Z".parse()?);
        let room_type = &rooms[0].entity_type;
        let query = QueryDocument::temporal_builder(window.clone()).entities([room_type.as_str()]);
        let query = if split {
            query.split_entities(EntitySplitting::Split).build()?
        } else {
            query.build()?
        };
        let snapshot_id = capture(&broker, &namespace, [query]).await?;
        let reader = broker.with_accept(Accept::any());
        let answer = reader.on_snapshot(&snapshot_id).temporal().query(window).entity_type(room_type).send().await?;
        let label = format!("cut short: {cut_short}, split: {split}");
        expect_that!(answer.items(), len(eq(4)), "{label}");
        for ((room, scope), stored) in rooms.iter().zip([Set("/b", 7), Set("/b", 7), Set("/a", 9), Set("/c", 7)]).zip(answer.items()) {
            expect_that!(stored.id, eq(&room.id), "{label}");
            expect_that!(stored.attributes.len(), eq(1), "{label}");
            expect_scopes(stored, &[scope])?;
        }
        broker.snapshots().delete(&snapshot_id).send().await?;
    }
    Ok(())
}
