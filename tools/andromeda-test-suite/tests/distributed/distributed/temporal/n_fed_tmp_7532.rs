//! A broker several registrations lead to is part of a merged entity once.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    scoped_rooms::{ScopeEvent::Set, hold_scoped, scope_pairs},
    shared_averages::numbered_rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// Pins: over a Room in the Scopes /a and /b with a temperature at broker A, and in /b from the same hour, /c and /d with
/// two later ones at broker B, which two registrations for the type Room and one for the type Hall lead to, Retrieve and
/// Query Temporal Evolution answer /a, /b, /c and /d once each and the three temperatures. From 08:30 they answer /c, in
/// force then, and /d once each and the two later temperatures, with lastN=2 the four Scopes and the same two, and as
/// `aggregatedValues` a `totalCount` of 3
/// Clause: 4.18, 4.5.5.3, 4.5.7, 5.7.3.4, 5.7.4.4
/// Recorded: a retrieval matches the registrations by the identifier alone, so the one for the type Hall leads to broker B
/// as well. "In case multiple representations of the same Entity have to be merged [...] the values of scope are merged",
/// and clause 4.5.6 gives a Scope no `instanceId`, so its value and its `observedAt` tell its events apart, whatever
/// `createdAt` and `modifiedAt` each broker gave them
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7532_a_broker_several_registrations_lead_to_is_merged_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let (a, b, c, d) = (Set("/a", 6), Set("/b", 7), Set("/c", 8), Set("/d", 9));
    hold_scoped(&room, &broker, &[a, b], &[8]).await?;
    hold_scoped(&room, &broker_b, &[b, c, d], &[9, 10]).await?;
    let halls = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(3)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(namespace.entity_type("Hall")?).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .operations([DistributedOperation::RetrieveTemporal, DistributedOperation::QueryTemporal])
        .build()?;
    let rooms = |number| numbered_rooms_at(&namespace, number, broker::peer(PeerRole::B)?, None);
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let mut cleanups = Vec::new();
    for (number, registration) in [(1, rooms(1)?), (2, rooms(2)?), (3, halls)] {
        broker.registrations().register(&registration).send().await?;
        cleanups.push(Cleanup::of(&broker).registration(&namespace.registration_id(number)?));
    }
    let values = [("format", "temporalValues")];
    let late = [("timerel", "after"), ("timeAt", "2026-11-06T08:30:00Z")];
    for (asking, scopes, temperatures) in [
        ([WINDOW.as_slice(), &values].concat(), vec![a, b, c, d], [8, 9, 10].as_slice()),
        ([late.as_slice(), &values].concat(), vec![c, d], &[9, 10]),
        ([WINDOW.as_slice(), &values, &[("lastN", "2")]].concat(), vec![a, b, c, d], &[9, 10]),
    ] {
        for (answer, path) in room.read(&broker, &asking).await? {
            expect_that!(answer.status(), eq(StatusCode::OK), "{path} {asking:?}");
            expect_that!(
                answer.body(),
                json_equals(&format!("{path}.scope.values"), scope_pairs(&scopes)),
                "{path} {asking:?}"
            );
            let held = format!("{path}.temperature.values");
            expect_that!(answer.body(), json_count(&held, temperatures.len()), "{path} {asking:?}");
            for (position, temperature) in temperatures.iter().enumerate() {
                expect_that!(answer.body(), json_equals(&format!("{held}[{position}][0]"), *temperature), "{path} {asking:?}");
            }
        }
    }
    let counting = [WINDOW.as_slice(), &[("format", "aggregatedValues"), ("aggrMethods", "totalCount")]].concat();
    for (answer, path) in room.read(&broker, &counting).await? {
        expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
        expect_that!(answer.body(), json_equals(&format!("{path}.temperature.totalCount[0][0]"), 3), "{path}");
    }
    Ok(())
}
