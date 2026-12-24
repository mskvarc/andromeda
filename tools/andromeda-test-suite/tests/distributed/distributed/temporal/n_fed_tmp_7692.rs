//! A split `scopeQ` reads the Scopes set in the window by a part without an Attribute instance there.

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

/// Pins: Room 1 is in the Scope /a from 09:00 at broker A, with a temperature at 13:00, and has one at 10:00 at broker B.
/// Room 2 is in /a from 09:00 at broker B, with a temperature at 05:00, and has one at 10:00 at broker A. Room 3 is in /b
/// from 09:00 at broker A, and Room 4 in /a from 13:00 at broker B, each with temperatures at 05:00 there and at 10:00 at
/// the other broker. Query Temporal Evolution with `splitEntities` and scopeQ=/a answers Rooms 1 and 2 with their Scope from
/// 08:00 to 12:00 and before 12:00, and counts their one temperature as `aggregatedValues`. From 08:00 on it answers Room 4
/// as well. Broker B is sent three requests for a window that opens and one for a window that doesn't. A Snapshot of the
/// query from 08:00 to 12:00 holds the same Scopes
/// Clause: 5.7.4.4, 4.18, 5.16.1.4
/// Recorded: the filters "have to be applied after the Entity information from different Context Sources and local
/// information, if there is any, has been aggregated", and a Scope is valid "from the time it has been set"
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7692_a_split_scope_query_reads_every_scope_of_the_window() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let rooms = [
        Room::of(&namespace, 1)?,
        Room::of(&namespace, 2)?,
        Room::of(&namespace, 3)?,
        Room::of(&namespace, 4)?,
    ];
    for (room, scoped, measured, scope, hour) in [
        (&rooms[0], &broker, &broker_b, Set("/a", 9), 13),
        (&rooms[1], &broker_b, &broker, Set("/a", 9), 5),
        (&rooms[2], &broker, &broker_b, Set("/b", 9), 5),
        (&rooms[3], &broker_b, &broker, Set("/a", 13), 5),
    ] {
        hold_scoped(room, scoped, &[scope], &[hour]).await?;
        hold_scoped(room, measured, &[], &[10]).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, relay.endpoint().clone(), None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room_type = &rooms[0].entity_type;
    let split = [("type", room_type.as_str()), ("scopeQ", "/a"), ("splitEntities", "true")];
    let to_noon = [
        ("timerel", "between"),
        ("timeAt", "2026-11-06T08:00:00Z"),
        ("endTimeAt", "2026-11-06T12:00:00Z"),
    ];
    let on = [("timerel", "after"), ("timeAt", "2026-11-06T08:00:00Z")];
    let before_noon = [("timerel", "before"), ("timeAt", "2026-11-06T12:00:00Z")];
    let mut sent = 0;
    for (window, selected, requests) in [(&to_noon[..], vec![9, 9], 3), (&on[..], vec![9, 9, 13], 3), (&before_noon[..], vec![9, 9], 1)] {
        let asking = [&split[..], window, &[("format", "temporalValues")]].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{window:?}");
        expect_that!(answer.body(), json_count("$", selected.len()), "{window:?}");
        for (position, hour) in selected.iter().enumerate() {
            let path = format!("$[{position}].scope.values");
            expect_that!(answer.body(), json_equals(&path, scope_pairs(&[Set("/a", *hour)])), "{window:?}");
        }
        sent += requests;
        let to_the_source = SourceRequest::new(Method::GET, "/ngsi-ld/v1/temporal/entities");
        expect_that!(relay.received_matching(&to_the_source).await?, len(eq(sent)), "{window:?}");
    }
    let counting = [&split[..], &to_noon, &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
    let counted = raw_temporal::query(&broker, &counting).await?;
    expect_that!(counted.status(), eq(StatusCode::OK));
    expect_that!(counted.body(), json_count("$", 2));
    for (position, room) in rooms[..2].iter().enumerate() {
        expect_that!(counted.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()));
        expect_that!(counted.body(), json_equals(&format!("$[{position}].temperature.totalCount[0][0]"), 1));
    }
    let window = TemporalQuery::between("2026-11-06T08:00:00Z".parse()?, "2026-11-06T12:00:00Z".parse()?);
    let captured = QueryDocument::temporal_builder(window.clone())
        .entities([room_type.as_str()])
        .scope_q("/a".parse::<ScopeQuery>()?)
        .split_entities(EntitySplitting::Split)
        .build()?;
    let snapshot_id = capture(&broker, &namespace, [captured]).await?;
    let reader = broker.with_accept(Accept::any());
    let stored = reader.on_snapshot(&snapshot_id).temporal().query(window).entity_type(room_type).send().await?;
    expect_that!(stored.items(), len(eq(2)));
    for stored in stored.items() {
        expect_scopes(stored, &[Set("/a", 9)])?;
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
