//! A Scope removed in the window is data of it, whoever holds the Entity.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::Room,
    scoped_rooms::{
        ScopeEvent::{Removed, Set},
        hold_scoped,
        scope_pairs,
    },
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: a Room has the Scope /a from 06:00 to 10:00 and a temperature at 05:00. Retrieve Temporal Evolution from 08:00
/// answers it with the Scope and its removal, and from 11:00 it answers 404. Query Temporal Evolution from 08:00 answers no
/// Room, and Retrieve as `aggregatedValues` answers 404, with and without a pick that keeps the id. All of it holds where
/// broker A holds the Room and where broker B does
/// Clause: 5.7.3.4, 5.7.4.4, 4.18, 4.5.7, 4.5.19
/// Recorded: a removal is represented with its `deletedAt`, and is "data corresponding to the temporal query interval" at that
/// time. A Query selects Entities "any of whose Attribute instances" match, and aggregates are of Attribute instances. A Scope
/// is none
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7691_a_scope_removed_in_the_window_is_data_of_it() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for holder in [&broker, &broker_b] {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        let events = [Set("/a", 6), Removed(10)];
        hold_scoped(&room, holder, &events, &[5]).await?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        let from = |hour| [("timerel", "after"), ("timeAt", hour)];
        let early = from("2026-11-06T08:00:00Z");
        let listing = [&early[..], &[("format", "temporalValues")]].concat();
        let retrieved = raw_temporal::retrieve(&broker, &room.id, &listing).await?;
        expect_that!(retrieved.status(), eq(StatusCode::OK));
        expect_that!(retrieved.body(), json_equals("$.scope.values", scope_pairs(&events)));
        let late = raw_temporal::retrieve(&broker, &room.id, &from("2026-11-06T11:00:00Z")).await?;
        expect_that!(late.status(), eq(StatusCode::NOT_FOUND));
        let querying = [&early[..], &[("type", room.entity_type.as_str())]].concat();
        let queried = raw_temporal::query(&broker, &querying).await?;
        expect_that!(queried.body(), json_count("$", 0));
        let counting = [&early[..], &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
        for pick in [&[][..], &[("pick", "id,temperature")]] {
            let counted = raw_temporal::retrieve(&broker, &room.id, &[&counting[..], pick].concat()).await?;
            expect_that!(counted.status(), eq(StatusCode::NOT_FOUND), "{pick:?}");
        }
    }
    Ok(())
}
