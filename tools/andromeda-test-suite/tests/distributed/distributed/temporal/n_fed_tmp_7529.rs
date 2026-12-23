//! The whole-range period of an aggregate ends on the last instance the answer holds, not on one its source holds beside.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// The query parameters one part of a request carries.
type Parameters<'p> = &'p [(&'p str, &'p str)];

/// The window of a query, the Rooms it names, what else it asks, how many Rooms it answers, their temperature averages and
/// the end of each period.
type Case<'c> = (Parameters<'c>, &'c str, Parameters<'c>, usize, &'c [u32], &'c str);

/// Pins: over Room 1, whose temperatures at 08:00 and 12:00 and humidity at 16:00 broker B holds, and Room 2, whose
/// humidity at 17:00 it holds, Query Temporal Evolution as `aggregatedValues` avg from 00:00 on answers Room 1 with a
/// temperature over the period from 00:00 to 12:00 under attrs=temperature, with and without `splitEntities`, and both Rooms
/// under pick=id,type,temperature. With Room 3, whose temperature at 14:00 broker A holds, both temperatures end at 14:00,
/// and under limit=1 each at the last one of its page. Between 00:00 and 18:00 the period ends at 18:00
/// Clause: 4.5.19.1, 5.7.4.4, 5.7.4.5
/// Recorded: an absent `aggrPeriodDuration` spans the time range of the query, and Andromeda reads an end the query leaves
/// open as the most recent instant the answer holds. A source of a split query isn't told `attrs`, and none is told `pick`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7529_a_whole_range_period_ends_on_the_last_instance_the_answer_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let (temperature, humidity) = (
        |value, hour| Reading::new("temperature", value, hour),
        |hour| Reading::new("humidity", 40, hour),
    );
    rooms[0].hold(&broker_b, &[temperature(20, 8), temperature(22, 12), humidity(16)]).await?;
    rooms[1].hold(&broker_b, &[humidity(17)]).await?;
    rooms[2].hold(&broker, &[temperature(24, 14)]).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let there = format!("{},{}", rooms[0].id, rooms[1].id);
    let everywhere = format!("{there},{}", rooms[2].id);
    let between = [
        ("timerel", "between"),
        ("timeAt", "2026-11-06T00:00:00Z"),
        ("endTimeAt", "2026-11-06T18:00:00Z"),
    ];
    let (attrs, pick) = (("attrs", "temperature"), ("pick", "id,type,temperature"));
    let (split, complete) = (("splitEntities", "true"), ("splitEntities", "false"));
    let (first, second) = ([("limit", "1")], [("limit", "1"), ("offset", "1")]);
    let cases: [Case<'_>; 9] = [
        (&WINDOW, &there, &[attrs, split], 1, &[21], "2026-11-06T12:00:00Z"),
        (&WINDOW, &there, &[attrs, complete], 1, &[21], "2026-11-06T12:00:00Z"),
        (&WINDOW, &there, &[pick, split], 2, &[21], "2026-11-06T12:00:00Z"),
        (&WINDOW, &there, &[pick, complete], 2, &[21], "2026-11-06T12:00:00Z"),
        (&WINDOW, &everywhere, &[attrs, split], 2, &[21, 24], "2026-11-06T14:00:00Z"),
        (&WINDOW, &everywhere, &[attrs, split, first[0]], 1, &[21], "2026-11-06T12:00:00Z"),
        (&WINDOW, &everywhere, &[attrs, split, second[0], second[1]], 1, &[24], "2026-11-06T14:00:00Z"),
        (&between, &there, &[attrs, split], 1, &[21], "2026-11-06T18:00:00Z"),
        (&between, &everywhere, &[attrs, split], 2, &[21, 24], "2026-11-06T18:00:00Z"),
    ];
    for (window, ids, asked, held, averages, end) in cases {
        let selecting = [
            ("type", rooms[0].entity_type.as_str()),
            ("id", ids),
            ("format", "aggregatedValues"),
            ("aggrMethods", "avg"),
        ];
        let asking = [window, &selecting, asked].concat();
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
        expect_that!(answer.body(), json_count("$", held), "{asking:?}");
        for (position, average) in averages.iter().enumerate() {
            let triple = format!("$[{position}].temperature.avg[0]");
            expect_that!(answer.body(), json_equals(&format!("{triple}[0]"), *average), "{asking:?}");
            expect_that!(answer.body(), json_equals(&format!("{triple}[1]"), "2026-11-06T00:00:00Z"), "{asking:?}");
            expect_that!(answer.body(), json_equals(&format!("{triple}[2]"), end), "{asking:?}");
        }
    }
    Ok(())
}
