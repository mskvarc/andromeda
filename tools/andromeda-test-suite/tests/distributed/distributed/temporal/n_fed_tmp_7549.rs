//! The last period of a window that is no multiple of `aggrPeriodDuration` is answered, whoever holds the Entity.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: over a Room with temperatures at 07:00, 09:00 and 10:00, Query and Retrieve Temporal Evolution as
/// `aggregatedValues` totalCount under aggrPeriodDuration=PT2H, between 07:00 and 10:30, answer one temperature from 07:00
/// to 09:00 and two from 09:00 to 11:00. They do so where broker A holds the Room and where broker B does
/// Clause: 4.5.19.0, 4.5.19.1, 5.7.3.4, 5.7.4.4
/// Recorded: the value of an aggregation method has "as many array elements as there are periods in the time range of the
/// query", and the range ends inside the last of them unless it is a multiple of the duration
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7549_the_last_period_of_a_source_may_end_after_the_window() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would lead to broker B too, and
    // the Room would be aggregated here over its instances.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    let readings = [7, 9, 10].map(|hour| Reading::new("temperature", 20, hour));
    rooms[0].hold(&broker, &readings).await?;
    rooms[1].hold(&broker::client(BrokerRole::B)?, &readings).await?;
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
        ("timeAt", "2026-11-06T07:00:00Z"),
        ("endTimeAt", "2026-11-06T10:30:00Z"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "totalCount"),
        ("aggrPeriodDuration", "PT2H"),
    ];
    for room in &rooms {
        for (answer, path) in room.read(&broker, &asking).await? {
            expect_that!(answer.status(), eq(StatusCode::OK), "{} {path}", room.id);
            let counts = format!("{path}.temperature.totalCount");
            expect_that!(answer.body(), json_count(&counts, 2), "{} {path}", room.id);
            for (position, (count, start, end)) in [(1, 7, 9), (2, 9, 11)].into_iter().enumerate() {
                let at = |hour| format!("2026-11-06T{hour:02}:00:00Z");
                let triple = format!("{counts}[{position}]");
                expect_that!(answer.body(), json_equals(&format!("{triple}[0]"), count), "{} {path}", room.id);
                expect_that!(answer.body(), json_equals(&format!("{triple}[1]"), at(start)), "{} {path}", room.id);
                expect_that!(answer.body(), json_equals(&format!("{triple}[2]"), at(end)), "{} {path}", room.id);
            }
        }
    }
    Ok(())
}
