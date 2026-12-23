//! A split entity no single instance of which meets the filter is answered as one held whole.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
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

/// Pins: over Room 1, whose temperature 10 broker A holds and 35 and a humidity broker B, Room 2, whose temperatures 10 and
/// 35 B holds, Room 3, whose same temperatures A holds, Room 4, whose temperature 35 A holds and 25 B, and Room 5, with a
/// temperature of 10 at each, Query Temporal Evolution under `splitEntities` with q=temperature>20;temperature<30 answers
/// Rooms 1, 2 and 3 with their `id` and `type` and no temperature and Room 4 with the 25, and counts 4, as
/// `temporalValues`, under lastN=1 and as `aggregatedValues` avg. Without attrs and with attrs=humidity Room 1 has its
/// humidity, with attrs=humidity it is the one Room answered and counted, and with attrs=temperature it has neither. Under
/// limit=1 each page holds the next of the four Rooms and counts 4
/// Clause: 5.7.4.4, 5.7.4.3, 4.9, 6.3.13
/// Recorded: the filters "have to be applied after the Entity information from different Context Sources and local
/// information, if there is any, has been aggregated", so the 10 of one broker and the 35 of another select a Room as those
/// of one do, and its representation includes "only the Attribute instances [...] which meet the temporal, query and
/// geoquery restrictions"
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7530_a_split_entity_no_single_instance_of_which_meets_q_is_answered_as_one_held_whole() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    let mut rooms = Vec::new();
    for (number, here, there) in [
        (1, vec![temperature(10, 8)], vec![temperature(35, 9), Reading::new("humidity", 40, 8)]),
        (2, vec![], vec![temperature(10, 8), temperature(35, 9)]),
        (3, vec![temperature(10, 8), temperature(35, 9)], vec![]),
        (4, vec![temperature(35, 9)], vec![temperature(25, 8)]),
        (5, vec![temperature(10, 8)], vec![temperature(10, 9)]),
    ] {
        let room = Room::of(&namespace, number)?;
        for (holder, readings) in [(&broker, here), (&broker_b, there)] {
            if !readings.is_empty() {
                room.hold(holder, &readings).await?;
            }
        }
        rooms.push(room);
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", rooms[0].entity_type.as_str()),
        ("q", "temperature>20;temperature<30"),
        ("splitEntities", "true"),
        ("count", "true"),
    ]);
    let representations: [(&[(&str, &str)], &str); 3] = [
        (&[("format", "temporalValues")], "values"),
        (&[("format", "temporalValues"), ("lastN", "1")], "values"),
        (&[("format", "aggregatedValues"), ("aggrMethods", "avg")], "avg"),
    ];
    let warm = |position: usize, member: &str| json_equals(&format!("$[{position}].temperature.{member}[0][0]"), 25);
    for (representation, member) in representations {
        for (attrs, answered, humid) in [
            (None, 4, true),
            (Some(("attrs", "temperature")), 4, false),
            (Some(("attrs", "humidity")), 1, true),
        ] {
            let asking = [selecting.as_slice(), representation, attrs.as_slice()].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
            expect_that!(
                answer.headers().get("ngsild-results-count"),
                some(eq(answered.to_string().as_str())),
                "{asking:?}"
            );
            expect_that!(answer.body(), json_count("$", answered), "{asking:?}");
            for (position, room) in rooms.iter().take(answered).enumerate() {
                expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()), "{asking:?}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("$[{position}].type"), room.entity_type.to_string()),
                    "{asking:?}"
                );
            }
            for emptied in 0..answered.min(3) {
                expect_that!(answer.body(), json_absent(&format!("$[{emptied}].temperature")), "{asking:?}");
            }
            if humid {
                expect_that!(answer.body(), json_equals(&format!("$[0].humidity.{member}[0][0]"), 40), "{asking:?}");
            } else {
                expect_that!(answer.body(), json_absent("$[0].humidity"), "{asking:?}");
            }
            if answered == 4 {
                expect_that!(answer.body(), json_count(&format!("$[3].temperature.{member}"), 1), "{asking:?}");
                expect_that!(answer.body(), warm(3, member), "{asking:?}");
            }
        }
        for (offset, room) in rooms.iter().take(4).enumerate() {
            let start = offset.to_string();
            let asking = [
                selecting.as_slice(),
                representation,
                &[("attrs", "temperature"), ("limit", "1"), ("offset", start.as_str())],
            ]
            .concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.headers().get("ngsild-results-count"), some(eq("4")), "{asking:?}");
            expect_that!(answer.body(), json_count("$", 1), "{asking:?}");
            expect_that!(answer.body(), json_equals("$[0].id", room.id.to_string()), "{asking:?}");
            if offset == 3 {
                expect_that!(answer.body(), warm(0, member), "{asking:?}");
            } else {
                expect_that!(answer.body(), json_absent("$[0].temperature"), "{asking:?}");
            }
        }
    }
    Ok(())
}
