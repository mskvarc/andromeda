//! The periods of a retrieval without a window start at the earliest instant recorded of the Entity, whoever holds it.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    raw_temporal,
    recording_relay::RecordingRelay,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};

/// The hours of the temperature readings every Room has, which periods of five hours laid from 04:00 divide in two, and
/// periods laid from the first of them don't.
const TEMPERATURES: [u32; 3] = [8, 9, 12];

/// Pins: over Rooms with temperatures at 08:00, 09:00 and 12:00 and a humidity at 04:00, Retrieve Temporal Evolution
/// without a window as `aggregatedValues` totalCount under aggrPeriodDuration=PT5H and attrs=temperature answers the
/// periods from 04:00 to 09:00 with one temperature and from 09:00 to 14:00 with two. It does so where broker A holds the
/// Room, where broker B does, where broker A holds the temperatures and broker B the humidity, or the other way round, and
/// where each holds some of the temperatures. Broker B is sent one request where it alone holds the Room
/// Clause: 4.5.19.1, 5.7.3.4
/// Recorded: a query lays its periods from its timeAt and the standard names no start where there is none. Andromeda lays
/// them from the earliest instant recorded of the Entity, which `attrs` doesn't move
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7548_the_periods_of_a_retrieval_without_a_window_start_with_the_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let broker_b = broker::client(BrokerRole::B)?;
    let relay = RecordingRelay::start(BrokerRole::B)?;
    let temperature = |hour| Reading::new("temperature", 20, hour);
    let every: Vec<Reading> = TEMPERATURES.map(temperature).to_vec();
    let humidity = vec![Reading::new("humidity", 40, 4)];
    let whole = [humidity.clone(), every.clone()].concat();
    let first = [humidity.clone(), vec![temperature(8)]].concat();
    let rest = vec![temperature(9), temperature(12)];
    let registration = rooms_at(&namespace, relay.endpoint().clone(), None)?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [
        ("format", "aggregatedValues"),
        ("aggrMethods", "totalCount"),
        ("aggrPeriodDuration", "PT5H"),
        ("attrs", "temperature"),
    ];
    // What broker A and broker B hold of each Room, and the requests broker B is sent.
    for (number, (here, there, sent)) in (1_u32..).zip([
        (whole.clone(), Vec::new(), 2),
        (Vec::new(), whole, 1),
        (every.clone(), humidity.clone(), 2),
        (humidity, every, 3),
        (first, rest, 3),
    ]) {
        let room = Room::of(&namespace, number)?;
        for (holder, readings) in [(&broker, &here), (&broker_b, &there)] {
            if !readings.is_empty() {
                room.hold(holder, readings).await?;
            }
        }
        let answer = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "Room {number}");
        expect_that!(answer.body(), json_count("$.temperature.totalCount", 2), "Room {number}");
        for (position, (count, start, end)) in [(1, 4, 9), (2, 9, 14)].into_iter().enumerate() {
            let triple = format!("$.temperature.totalCount[{position}]");
            let at = |hour| format!("2026-11-06T{hour:02}:00:00Z");
            expect_that!(answer.body(), json_equals(&format!("{triple}[0]"), count), "Room {number}");
            expect_that!(answer.body(), json_equals(&format!("{triple}[1]"), at(start)), "Room {number}");
            expect_that!(answer.body(), json_equals(&format!("{triple}[2]"), at(end)), "Room {number}");
        }
        let to_the_room = SourceRequest::new(Method::GET, &format!("/ngsi-ld/v1/temporal/entities/{}", room.id));
        expect_that!(relay.received_matching(&to_the_room).await?, len(eq(sent)), "Room {number}");
    }
    Ok(())
}
