//! A split `scopeQ` answers the Scope that selected an Entity, whichever broker has it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, expect_scopes, hold_scoped, scope_pairs},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::Accept,
    query::{EntitySplitting, scope_query::ScopeQuery, temporal_query::TemporalQuery},
    snapshot::QueryDocument,
};

/// The start of the window, after every Scope but the last of Room 2.
const OPENING: &str = "2026-11-06T08:00:00Z";

/// Pins: Room 1 is in the Scope /a from 06:00 at broker A, with a temperature at 09:00, and in /b from 07:00 at broker B,
/// with one at 05:00. Room 2 is in /a from 06:00 at broker A, with a temperature at 09:00, and in /b from 07:00 and /c
/// from 10:00 at broker B, with one at 11:00. Room 3 is in /b from 07:00 at broker A, with a temperature at 09:00, and in /a
/// from 06:00 at broker B, with one at 11:00. Query Temporal Evolution with `splitEntities` from 08:00 answers the Rooms
/// under scopeQ=/b, Rooms 1 and 3 with /b alone and Room 2 with /b and /c, each with the time it was set, and no Room under
/// scopeQ=/a. Broker B is sent three requests for each query. A Snapshot of the first query holds the same Scopes
/// Clause: 5.7.4.4, 4.18, 5.16.1.4
/// Recorded: "there shall at most be one instance of the scope property per Entity", valid "from the time it has been set
/// until the time it has been explicitly removed", so the one that ended /a is the one in force at 08:00
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7551_a_split_scope_query_answers_the_scope_that_selected() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    for room in &rooms[..2] {
        hold_scoped(room, &broker, &[Set("/a", 6)], &[9]).await?;
    }
    hold_scoped(&rooms[0], &broker_b, &[Set("/b", 7)], &[5]).await?;
    hold_scoped(&rooms[1], &broker_b, &[Set("/b", 7), Set("/c", 10)], &[11]).await?;
    hold_scoped(&rooms[2], &broker, &[Set("/b", 7)], &[9]).await?;
    hold_scoped(&rooms[2], &broker_b, &[Set("/a", 6)], &[11]).await?;
    let answered = [vec![Set("/b", 7)], vec![Set("/b", 7), Set("/c", 10)], vec![Set("/b", 7)]];
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room_type = &rooms[0].entity_type;
    for (sent, (scope_q, selected)) in [("/b", 3), ("/a", 0)].into_iter().enumerate() {
        let asking = [
            ("type", room_type.as_str()),
            ("timerel", "after"),
            ("timeAt", OPENING),
            ("scopeQ", scope_q),
            ("splitEntities", "true"),
            ("format", "temporalValues"),
        ];
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{scope_q}");
        expect_that!(answer.body(), json_count("$", selected), "{scope_q}");
        for (position, scopes) in answered.iter().enumerate().take(selected) {
            let path = format!("$[{position}].scope.values");
            expect_that!(answer.body(), json_equals(&path, scope_pairs(scopes)), "{scope_q}");
        }
        let to_the_source = SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities");
        expect_that!(relay.received_matching(&to_the_source).await?, len(eq((sent + 1) * 3)), "{scope_q}");
    }
    let window = TemporalQuery::after(OPENING.parse()?);
    let split = QueryDocument::temporal_builder(window.clone())
        .entities([room_type.as_str()])
        .scope_q("/b".parse::<ScopeQuery>()?)
        .split_entities(EntitySplitting::Split)
        .build()?;
    let snapshot_id = capture(&broker, &namespace, [split]).await?;
    let reader = broker.with_accept(Accept::any());
    let stored = reader.on_snapshot(&snapshot_id).temporal().query(window).entity_type(room_type).send().await?;
    expect_that!(stored.items(), len(eq(3)));
    for (stored, scopes) in stored.items().iter().zip(&answered) {
        expect_scopes(stored, scopes)?;
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
