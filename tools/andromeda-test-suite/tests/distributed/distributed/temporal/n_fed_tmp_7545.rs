//! The whole-range period of a page of Entities is the one of the Entities it holds.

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

/// Pins: over Rooms 1 to 4, whose last temperatures are of 14:00, 12:00, 10:00 and 09:00, Query Temporal Evolution as
/// `aggregatedValues` totalCount and count=true answers, page by page of limit=1, the period that ends at the Room's own
/// last temperature, and of limit=2 the periods to 14:00 and to 10:00 for both Rooms of a page, whether broker A holds all
/// four or broker B holds Rooms 2 and 3
/// Clause: 4.5.19.1, 5.5.9, 5.7.4.4
/// Recorded: Andromeda reads an end the query leaves open as the most recent instant the answer holds, and an Entity of
/// another page is none it holds
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7545_a_page_ends_on_the_last_instance_of_its_own_entities() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for beside in [&broker, &broker_b] {
        let namespace = Namespace::fresh();
        let mut room_type = None;
        for (number, last, holder) in [(1, 14, &broker), (2, 12, beside), (3, 10, beside), (4, 9, &broker)] {
            let room = Room::of(&namespace, number)?;
            room.hold(holder, &[Reading::new("temperature", 20, 8), Reading::new("temperature", 22, last)])
                .await?;
            room_type = Some(room.entity_type);
        }
        let room_type = room_type.or_fail()?;
        broker
            .registrations()
            .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        for (limit, ends) in [("1", &[14, 12, 10, 9][..]), ("2", &[14, 10])] {
            for (page, end) in ends.iter().enumerate() {
                let held = 4 / ends.len();
                let offset = (page * held).to_string();
                let asking = [
                    &WINDOW[..],
                    &[("type", room_type.as_str()), ("format", "aggregatedValues"), ("aggrMethods", "totalCount")],
                    &[("count", "true"), ("limit", limit), ("offset", &offset)],
                ]
                .concat();
                let answer = raw_temporal::query(&broker, &asking).await?;
                expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
                expect_that!(answer.headers().get("ngsild-results-count"), some(eq("4")), "{asking:?}");
                expect_that!(answer.body(), json_count("$", held), "{asking:?}");
                for position in 0..held {
                    let triple = format!("$[{position}].temperature.totalCount[0]");
                    expect_that!(answer.body(), json_equals(&format!("{triple}[0]"), 2), "{asking:?}");
                    expect_that!(answer.body(), json_equals(&format!("{triple}[1]"), "2026-11-06T00:00:00Z"), "{asking:?}");
                    expect_that!(
                        answer.body(),
                        json_equals(&format!("{triple}[2]"), format!("2026-11-06T{end:02}:00:00Z")),
                        "{asking:?}"
                    );
                }
            }
        }
    }
    Ok(())
}
