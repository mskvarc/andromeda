//! An entity a filter leaves no listed instance of is answered without it.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
    scoped_rooms::{ScopeEvent::Set, evolution_in_scopes},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;
use std::slice;

/// Pins: over Room 1, whose Scope, temperatures 10 and 50 and humidity broker B holds, Room 2, whose same temperatures broker A
/// and humidity broker B hold, and Room 3, whose temperatures 25 and 50 broker B holds, Query Temporal Evolution under
/// `splitEntities` with attrs=temperature and q=temperature>20;temperature<30 answers and counts the three Rooms, Rooms 1
/// and 2 with their `id` and `type` alone and Room 3 with the 25, as `temporalValues`, under lastN=1 and as
/// `aggregatedValues` avg, and the same without `splitEntities`
/// Clause: 5.7.4.4, 5.7.4.3, 4.9
/// Recorded: step S1 selects the Rooms by "any of whose Attribute instances (corresponding to the Attributes specified by
/// the query [...]) match the temporal restrictions", and the query is "checked against all the Attribute instances
/// resulting from the initial filtering performed by the temporal query", so the 10 and the 50 select Rooms 1 and 2
/// together. The last step then decides what "to include in their temporal representation", "only the Attribute instances
/// [...] which meet the temporal, query and geoquery restrictions", and neither temperature meets both conditions
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7520_an_entity_left_no_listed_instance_by_the_filter_is_answered_without_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let outside = [Reading::new("temperature", 10, 8), Reading::new("temperature", 50, 9)];
    let humidity = Reading::new("humidity", 40, 8);
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let scoped = evolution_in_scopes(&rooms[0], &[Set("/a", 6)], &[outside.as_slice(), slice::from_ref(&humidity)].concat())?;
    broker_b.temporal().create_or_update(&scoped).send().await?.created()?;
    rooms[1].hold(&broker, &outside).await?;
    rooms[1].hold(&broker_b, &[humidity]).await?;
    rooms[2]
        .hold(&broker_b, &[Reading::new("temperature", 25, 8), Reading::new("temperature", 50, 9)])
        .await?;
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
        ("type", rooms[2].entity_type.as_str()),
        ("attrs", "temperature"),
        ("q", "temperature>20;temperature<30"),
        ("count", "true"),
    ]);
    let representations: [(&[(&str, &str)], &str); 3] = [
        (&[("format", "temporalValues")], "values"),
        (&[("format", "temporalValues"), ("lastN", "1")], "values"),
        (&[("format", "aggregatedValues"), ("aggrMethods", "avg")], "avg"),
    ];
    for (representation, member) in representations {
        for split in ["true", "false"] {
            let asking = [selecting.as_slice(), representation, &[("splitEntities", split)]].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
            expect_that!(answer.headers().get("ngsild-results-count"), some(eq("3")), "{asking:?}");
            expect_that!(answer.body(), json_count("$", 3), "{asking:?}");
            for (position, room) in rooms.iter().enumerate() {
                expect_that!(answer.body(), json_equals(&format!("$[{position}].id"), room.id.to_string()), "{asking:?}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("$[{position}].type"), room.entity_type.to_string()),
                    "{asking:?}"
                );
                expect_that!(answer.body(), json_absent(&format!("$[{position}].humidity")), "{asking:?}");
            }
            for emptied in ["$[0].temperature", "$[1].temperature"] {
                expect_that!(answer.body(), json_absent(emptied), "{asking:?}");
            }
            expect_that!(answer.body(), json_count(&format!("$[2].temperature.{member}"), 1), "{asking:?}");
            expect_that!(answer.body(), json_equals(&format!("$[2].temperature.{member}[0][0]"), 25), "{asking:?}");
        }
    }
    Ok(())
}
