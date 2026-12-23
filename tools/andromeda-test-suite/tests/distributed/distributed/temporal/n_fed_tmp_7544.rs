//! Every whole-range aggregate of one answer starts and ends at the same instants, whichever broker computed it.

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
use bytes::Bytes;
use googletest::prelude::*;
use http::StatusCode;
use std::slice;

/// The window that leaves its start open.
const BEFORE: [(&str, &str); 2] = [("timerel", "before"), ("timeAt", "2026-11-06T23:00:00Z")];

/// Pins: over Room 1, whose temperatures at 09:00 and 14:00 broker A holds, and Room 2, whose temperatures at 08:00 and
/// 12:00 and humidities at 04:00 and 17:00 broker B holds, Query Temporal Evolution without `splitEntities` as
/// `aggregatedValues` totalCount answers both temperatures over the period from 00:00 to 14:00 after 00:00, and from 08:00
/// to 23:00 before 23:00, under attrs=temperature, pick=id,type,temperature and omit=humidity. Retrieve and Query of Room 2
/// alone answer the period from 00:00 to 12:00, from 08:00 to 23:00, and Retrieve without a window from 08:00 to 12:00.
/// With no list each period reaches the humidities too, from 04:00 and to 17:00
/// Clause: 4.5.19.1, 5.7.3.4, 5.7.3.5, 5.7.4.4, 5.7.4.5
/// Recorded: an absent `aggrPeriodDuration` spans the time range of the query, whoever holds an Entity, and Andromeda reads
/// a side the query leaves open as the extreme instant the answer holds
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7544_every_whole_range_aggregate_of_an_answer_shares_one_period() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?];
    let reading = |attribute, hour| Reading::new(attribute, 20, hour);
    rooms[0].hold(&broker, &[reading("temperature", 9), reading("temperature", 14)]).await?;
    let there = [("temperature", 8), ("temperature", 12), ("humidity", 4), ("humidity", 17)];
    rooms[1].hold(&broker_b, &there.map(|(attribute, hour)| reading(attribute, hour))).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let counting = [("format", "aggregatedValues"), ("aggrMethods", "totalCount")];
    let listed = [("attrs", "temperature"), ("pick", "id,type,temperature"), ("omit", "humidity")];
    let lists = listed.iter().map(slice::from_ref).chain([&[][..]]);
    for list in lists {
        // Without a list the humidities are in the answer.
        let (first, last_there, last) = if list.is_empty() { (4, 17, 17) } else { (8, 12, 14) };
        for (window, everywhere, there) in [
            (&WINDOW[..], Some((0, last)), (0, last_there)),
            (&BEFORE[..], Some((first, 23)), (first, 23)),
            (&[][..], None, (first, last_there)),
        ] {
            let asking = [window, &counting, list].concat();
            let expect_period = |body: &Bytes, path: &str, (start, end): (u32, u32)| {
                let triple = format!("{path}.temperature.totalCount[0]");
                expect_that!(body, json_equals(&format!("{triple}[0]"), 2), "{asking:?}");
                expect_that!(
                    body,
                    json_equals(&format!("{triple}[1]"), format!("2026-11-06T{start:02}:00:00Z")),
                    "{asking:?}"
                );
                expect_that!(body, json_equals(&format!("{triple}[2]"), format!("2026-11-06T{end:02}:00:00Z")), "{asking:?}");
            };
            if let Some(period) = everywhere {
                let querying = [&asking[..], &[("type", rooms[0].entity_type.as_str())]].concat();
                let answer = raw_temporal::query(&broker, &querying).await?;
                expect_that!(answer.status(), eq(StatusCode::OK), "{querying:?}");
                expect_that!(answer.body(), json_count("$", 2), "{querying:?}");
                for path in ["$[0]", "$[1]"] {
                    expect_period(answer.body(), path, period);
                }
                for (answer, path) in rooms[1].read(&broker, &asking).await? {
                    expect_period(answer.body(), path, there);
                }
            } else {
                let answer = raw_temporal::retrieve(&broker, &rooms[1].id, &asking).await?;
                expect_period(answer.body(), "$", there);
            }
        }
    }
    Ok(())
}
