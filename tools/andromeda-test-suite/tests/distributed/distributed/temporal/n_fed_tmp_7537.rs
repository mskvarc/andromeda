//! The Scope in force when the window opens is the latest any holder of a merged entity set.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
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

/// Pins: between 09:00 and 13:00, Retrieve and Query Temporal Evolution answer a Room broker A holds alone, in /a from
/// 06:00, /b from 07:00, /c from 08:00 and /d from 10:00, with the Scopes /c and /d and the time each was set, and answer the
/// same where A holds the first two and broker B the others, where B holds all of them, and where B holds /b and /c and A
/// the others. A Room A holds in /a and then out of any Scope from 08:00, and B holds a temperature of, is answered with the
/// removal alone, and one in /a at A and out of any Scope from 08:00 at B with both
/// Clause: 4.18, 4.11, 4.8, 5.7.3.4, 5.7.4.4
/// Recorded: a Scope "is considered valid from the time it has been set until the time it has been explicitly removed",
/// and the example of annex C, clause C.5.16, answers one set an hour before its window opens with that time
/// Recorded: a removal is answered with its `deletedAt`, the time its broker recorded it, and without the `observedAt` a
/// client dated it back to. Where another broker set the Scope, nothing in the answer says that the removal came later
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7537_the_scope_in_force_when_the_window_opens_is_the_latest_any_holder_set() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let (a, b, c, d) = (Set("/a", 6), Set("/b", 7), Set("/c", 8), Set("/d", 10));
    let mut rooms = Vec::new();
    for (number, here, there, answered) in [
        (1, vec![a, b, c, d], vec![], vec![c, d]),
        (2, vec![a, b], vec![c, d], vec![c, d]),
        (3, vec![], vec![a, b, c, d], vec![c, d]),
        (4, vec![a, d], vec![b, c], vec![c, d]),
    ] {
        let room = Room::of(&namespace, number)?;
        let mut temperatures = 0;
        for (holder, events, hour) in [(&broker, here, 11), (&broker_b, there, 12)] {
            if !events.is_empty() {
                hold_scoped(&room, holder, &events, &[hour]).await?;
                temperatures += 1;
            }
        }
        rooms.push((room, answered, temperatures));
    }
    let (removed_here, removed_there) = (Room::of(&namespace, 5)?, Room::of(&namespace, 6)?);
    hold_scoped(&removed_here, &broker, &[a, Removed(8)], &[11]).await?;
    hold_scoped(&removed_here, &broker_b, &[], &[12]).await?;
    hold_scoped(&removed_there, &broker, &[a], &[11]).await?;
    hold_scoped(&removed_there, &broker_b, &[Removed(8)], &[12]).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [
        ("timerel", "between"),
        ("timeAt", "2026-11-06T09:00:00Z"),
        ("endTimeAt", "2026-11-06T13:00:00Z"),
        ("format", "temporalValues"),
    ];
    for (room, answered, temperatures) in &rooms {
        for (answer, path) in room.read(&broker, &asking).await? {
            expect_that!(answer.status(), eq(StatusCode::OK), "{path} of {}", room.id);
            expect_that!(
                answer.body(),
                json_equals(&format!("{path}.scope.values"), scope_pairs(answered)),
                "{path} of {}",
                room.id
            );
            expect_that!(
                answer.body(),
                json_count(&format!("{path}.temperature.values"), *temperatures),
                "{path} of {}",
                room.id
            );
        }
    }
    for (room, scopes) in [(&removed_here, &["urn:ngsi-ld:null"][..]), (&removed_there, &["/a", "urn:ngsi-ld:null"])] {
        for (answer, path) in room.read(&broker, &asking).await? {
            expect_that!(
                answer.body(),
                json_count(&format!("{path}.scope.values"), scopes.len()),
                "{path} of {}",
                room.id
            );
            for (position, scope) in scopes.iter().enumerate() {
                expect_that!(
                    answer.body(),
                    json_equals(&format!("{path}.scope.values[{position}][0]"), *scope),
                    "{path} of {}",
                    room.id
                );
            }
        }
    }
    Ok(())
}
