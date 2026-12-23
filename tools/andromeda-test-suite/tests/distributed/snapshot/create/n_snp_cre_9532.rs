//! A capture stores the Scope in force when its window opens, though the first instance of the entity lies past the first
//! page of the source that holds it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    captured_rooms::capture,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::Room,
    scoped_rooms::{ScopeEvent::Set, expect_scopes, hold_scoped},
    shared_averages::rooms_at,
    shared_instance::HeldTemperatures,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, query::temporal_query::TemporalQuery, snapshot::QueryDocument};

/// Pins: the peer broker B holds 1,100 temperatures of Room 1 from 09:00 on, more than one answer holds, and Rooms 2 and
/// 3 in the Scope /a from 06:00 on, each with a temperature at 20:00. Broker A holds Room 3 in the Scope /b from 05:00 on
/// with a temperature at 08:00. A Snapshot with one temporal query from 07:00 without `lastN` holds Rooms 2 and 3 in /a,
/// set at 06:00, alone
/// Clause: 5.16.1.4, 5.7.4.4, 4.18, 6.3.10
/// Recorded: a Scope "is considered valid from the time it has been set until the time it has been explicitly removed", so
/// the latest one set by 07:00 is in force there, whichever broker holds it
#[gtest]
#[tokio::test]
async fn n_snp_cre_9532_a_capture_stores_the_scope_in_force_of_an_entity_past_the_first_page() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room = |number| Room::of(&namespace, number);
    HeldTemperatures::default().each_second(0..1_100)?.hold(&broker_b, &room(1)?).await?;
    for number in [2, 3] {
        hold_scoped(&room(number)?, &broker_b, &[Set("/a", 6)], &[20]).await?;
    }
    hold_scoped(&room(3)?, &broker, &[Set("/b", 5)], &[8]).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let window = TemporalQuery::after("2026-11-06T07:00:00Z".parse()?);
    let room_type = room(1)?.entity_type;
    let snapshot_id = capture(
        &broker,
        &namespace,
        [QueryDocument::temporal_builder(window.clone()).entities([room_type.as_str()]).build()?],
    )
    .await?;
    let reader = broker.with_accept(Accept::any());
    // The Scope in force when a window opens is answered with it, one an earlier window reaches back to with that.
    for opening in ["2026-11-06T07:00:00Z", "2026-11-06T00:00:00Z"] {
        let evening = TemporalQuery::after(opening.parse()?);
        for number in [2, 3] {
            let room = room(number)?;
            let answer = reader
                .on_snapshot(&snapshot_id)
                .temporal()
                .query(evening.clone())
                .entity_type(&room.entity_type)
                .ids([room.id.clone()])
                .send()
                .await?;
            expect_that!(answer.items(), len(eq(1)), "Room {number} from {opening}");
            expect_scopes(answer.items().first().or_fail()?, &[Set("/a", 6)])?;
        }
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
