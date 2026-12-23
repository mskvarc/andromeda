//! lastN leaves the Scope history of an entity whole when a context source takes part.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Room, WINDOW},
    scoped_rooms::{ScopeEvent::Set, hold_scoped, scope_pairs},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::{StatusCode, header::CONTENT_RANGE};

/// Pins: over Room 1, in the Scopes /a and /b with a temperature at broker A and in /c and /d with a later one at broker
/// B, and Rooms 2 and 3, each in /a and /b with two temperatures at A alone and at B alone, Retrieve Temporal Evolution of
/// each and Query Temporal Evolution of the three with lastN=1, with and without `splitEntities`, answer 200 without a
/// Content-Range, every Scope of each Room with the time it was set, and the latest temperature alone
/// Clause: 4.18, 4.5.6, 5.7.3.4, 5.7.4.4
/// Recorded: a Scope "is considered valid from the time it has been set until the time it has been explicitly removed",
/// and lastN is "a number, n, of Attribute instances which shall correspond to the last n timestamps". Clause 4.5.6 names
/// the Scope beside "each Property and Relationship"
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7531_last_n_leaves_the_scopes_of_a_merged_entity_whole() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let (earlier, later) = ([Set("/a", 6), Set("/b", 7)], [Set("/c", 8), Set("/d", 9)]);
    hold_scoped(&rooms[0], &broker, &earlier, &[8]).await?;
    hold_scoped(&rooms[0], &broker_b, &later, &[9]).await?;
    hold_scoped(&rooms[1], &broker, &earlier, &[7, 8]).await?;
    hold_scoped(&rooms[2], &broker_b, &earlier, &[7, 8]).await?;
    let held = [([earlier, later].concat(), 9), (earlier.to_vec(), 8), (earlier.to_vec(), 8)];
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [WINDOW.as_slice(), &[("lastN", "1"), ("format", "temporalValues")]].concat();
    let mut answers = Vec::new();
    for (position, room) in rooms.iter().enumerate() {
        answers.push((raw_temporal::retrieve(&broker, &room.id, &asking).await?, vec![("$".to_owned(), position)]));
    }
    for split in ["true", "false"] {
        let selecting = [asking.as_slice(), &[("type", rooms[0].entity_type.as_str()), ("splitEntities", split)]].concat();
        let queried = (0..rooms.len()).map(|position| (format!("$[{position}]"), position)).collect();
        answers.push((raw_temporal::query(&broker, &selecting).await?, queried));
    }
    for (answer, answered) in &answers {
        expect_that!(answer.status(), eq(StatusCode::OK), "{answered:?}");
        expect_that!(answer.headers().contains_key(CONTENT_RANGE), eq(false), "{answered:?}");
        for (path, position) in answered {
            let (scopes, latest) = &held[*position];
            expect_that!(answer.body(), json_equals(&format!("{path}.id"), rooms[*position].id.to_string()));
            expect_that!(answer.body(), json_equals(&format!("{path}.scope.values"), scope_pairs(scopes)), "{answered:?}");
            expect_that!(answer.body(), json_count(&format!("{path}.temperature.values"), 1), "{answered:?}");
            expect_that!(answer.body(), json_equals(&format!("{path}.temperature.values[0][0]"), *latest), "{answered:?}");
        }
    }
    Ok(())
}
