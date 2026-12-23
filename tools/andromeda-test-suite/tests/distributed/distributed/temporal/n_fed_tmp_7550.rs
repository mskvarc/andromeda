//! A Scope set before the window is no data in it, whoever holds the Entity.

use andromeda_test_suite::{
    body_json::{json_count, json_equals, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::Room,
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: Room 1 has the Scope /a from 06:00 and a temperature at 09:00, Room 2 the Scope alone. In a window from 23:00
/// Retrieve Temporal Evolution of either answers 404, and Query no Room, normalized, as `temporalValues`, and under a pick
/// that leaves the Scope out. From 07:00 Retrieve answers Room 1 with its Scope of 06:00, and 404 for Room 2. Without a
/// window it answers Room 2 with its Scope, and as `aggregatedValues` by its id and type. All of it holds where broker A
/// holds the Rooms and where broker B does
/// Clause: 5.7.3.4, 5.7.4.4, 4.18
/// Recorded: "if the time series, for all the concerned Attributes of an Entity, does not include data corresponding to the
/// temporal query interval, then such Entity shall be removed". The Scope in force in the window was set before it
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7550_a_scope_set_before_the_window_is_no_data_in_it() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for holder in [&broker, &broker_b] {
        let namespace = Namespace::fresh();
        let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
        let temperature = r#", "temperature": [{"type": "Property", "value": 21, "observedAt": "2026-11-06T09:00:00Z"}]"#;
        for (room, attributes) in rooms.iter().zip([temperature, ""]) {
            let evolution = format!(
                r#"{{"id": "{}", "type": "{}", "scope": [{{"type": "Property", "value": "/a", "observedAt": "2026-11-06T06:00:00Z"}}]{attributes}}}"#,
                room.id, room.entity_type
            );
            let created = raw_temporal::create(holder, &evolution).await?;
            expect_that!(created.status(), eq(StatusCode::CREATED), "the body of the answer is {:?}", created.body());
        }
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let from = |hour| [("timerel", "after"), ("timeAt", hour)];
        let late = from("2026-11-06T23:00:00Z");
        for form in [&[][..], &[("format", "temporalValues")], &[("pick", "id,type,temperature")]] {
            let asking = [&late[..], form].concat();
            for room in &rooms {
                let retrieved = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
                expect_that!(retrieved.status(), eq(StatusCode::NOT_FOUND), "{} {asking:?}", room.id);
            }
            let querying = [&asking[..], &[("type", rooms[0].entity_type.as_str())]].concat();
            let queried = raw_temporal::query(&broker, &querying).await?;
            expect_that!(queried.body(), json_count("$", 0), "{querying:?}");
        }
        let early = from("2026-11-06T07:00:00Z");
        let first = raw_temporal::retrieve(&broker, &rooms[0].id, &early).await?;
        expect_that!(first.status(), eq(StatusCode::OK));
        expect_that!(first.body(), json_exists("$.temperature"));
        expect_that!(first.body(), json_equals("$.scope[0].observedAt", "2026-11-06T06:00:00Z"));
        let second = raw_temporal::retrieve(&broker, &rooms[1].id, &early).await?;
        expect_that!(second.status(), eq(StatusCode::NOT_FOUND));
        let whole = raw_temporal::retrieve(&broker, &rooms[1].id, &[]).await?;
        expect_that!(whole.status(), eq(StatusCode::OK));
        expect_that!(whole.body(), json_exists("$.scope"));
        let counting = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
        let counted = raw_temporal::retrieve(&broker, &rooms[1].id, &counting).await?;
        expect_that!(counted.status(), eq(StatusCode::OK));
        expect_that!(counted.body(), json_equals("$.id", rooms[1].id.to_string()));
    }
    Ok(())
}
