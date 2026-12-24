//! A retrieval answers the Scope in force of the whole Entity, though the part that holds it has no data in the window.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, hold_scoped, scope_pairs},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: Room 1 has the Scope /a from 06:00 and a temperature at 05:00 at broker A, and one at 09:00 at broker B. Room 2 has
/// the Scope /b from 07:00 and a temperature at 05:00 at broker A, and the Scope /a from 06:00 and a temperature at 09:00 at
/// broker B. Retrieve Temporal Evolution from 08:00 answers Room 1 in /a and Room 2 in /b alone, each with its temperature
/// of 09:00, and the Scope and nothing else under `pick=scope` and under an `omit` of every other member. From 10:00 it
/// answers 404 for both
/// Clause: 5.7.3.4, 4.18, 4.5.5, 4.21
/// Recorded: "if the time series, for all the concerned Attributes of an Entity, does not include data corresponding to the
/// temporal query interval, then such Entity shall be removed", which is asked of what the parts are merged to. There is "at
/// most [...] one instance of the scope property per Entity", valid until the next one is set
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7690_the_scope_of_a_part_without_data_is_the_entitys() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    hold_scoped(&rooms[0], &broker, &[Set("/a", 6)], &[5]).await?;
    hold_scoped(&rooms[0], &broker_b, &[], &[9]).await?;
    hold_scoped(&rooms[1], &broker, &[Set("/b", 7)], &[5]).await?;
    hold_scoped(&rooms[1], &broker_b, &[Set("/a", 6)], &[9]).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let from = |hour| [("timerel", "after"), ("timeAt", hour), ("format", "temporalValues")];
    for (room, scope) in rooms.iter().zip([Set("/a", 6), Set("/b", 7)]) {
        let early = from("2026-11-06T08:00:00Z");
        let whole = raw_temporal::retrieve(&broker, &room.id, &early).await?;
        expect_that!(whole.status(), eq(StatusCode::OK), "{}", room.id);
        expect_that!(whole.body(), json_equals("$.scope.values", scope_pairs(&[scope])), "{}", room.id);
        expect_that!(whole.body(), json_equals("$.temperature.values[0][0]", 9), "{}", room.id);
        for scope_alone in [("pick", "scope"), ("omit", "id,type,temperature")] {
            let reduced = raw_temporal::retrieve(&broker, &room.id, &[&early[..], &[scope_alone]].concat()).await?;
            expect_that!(reduced.status(), eq(StatusCode::OK), "{} {scope_alone:?}", room.id);
            expect_that!(
                reduced.body(),
                json_equals("$.scope.values", scope_pairs(&[scope])),
                "{} {scope_alone:?}",
                room.id
            );
            for member in ["$.id", "$.type", "$.temperature"] {
                expect_that!(reduced.body(), json_absent(member), "{} {scope_alone:?}", room.id);
            }
        }
        let late = raw_temporal::retrieve(&broker, &room.id, &from("2026-11-06T10:00:00Z")).await?;
        expect_that!(late.status(), eq(StatusCode::NOT_FOUND), "{}", room.id);
        expect_that!(late.body(), json_exists("$.detail"));
    }
    Ok(())
}
