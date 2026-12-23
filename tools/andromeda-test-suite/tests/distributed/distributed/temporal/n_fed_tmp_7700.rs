//! An aggregate over an Attribute this broker alone recorded and one a source alone recorded is not refused.

use andromeda_test_suite::{
    body_json::json_count,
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

/// The Attribute only broker A records.
const HERE: &str = "carbonDioxide7700";

/// The Attributes only broker B records.
const THERE: [&str; 2] = ["soundLevel7700", "illuminance7700"];

/// Pins: broker A holds a Room with one Attribute and broker B another Room with two others. Over a window after every
/// reading, Query Temporal Evolution as `aggregatedValues` max over the Attribute of broker A and one or both of broker B
/// answers 200 with no Room, and Retrieve of either Room 404
/// Clause: 5.7.4.4, 5.7.3.4, 4.5.19.1
/// Recorded: "if an aggregated temporal representation is requested and any of the requested Attributes is not eligible for
/// at least one of the aggregation methods specified in the request parameters, then an error of type `InvalidRequest`
/// shall be raised". Each of the Attributes was recorded with numbers, by one broker or the other, though neither recorded
/// them all
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7700_an_attribute_each_broker_alone_recorded_is_not_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = broker::client(BrokerRole::B)?;
    let (held_here, held_there) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    held_here.hold(&broker, &[Reading::new(HERE, 400, 8)]).await?;
    held_there.hold(&source, &THERE.map(|attribute| Reading::new(attribute, 40, 9))).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let one = format!("{HERE},{}", THERE[0]);
    let every = format!("{one},{}", THERE[1]);
    for attrs in [&one, &every] {
        let asking = [
            ("timerel", "after"),
            ("timeAt", "2026-11-06T23:00:00Z"),
            ("format", "aggregatedValues"),
            ("aggrMethods", "max"),
            ("attrs", attrs.as_str()),
        ];
        for room in [&held_here, &held_there] {
            let [(retrieved, _), (queried, _)] = room.read(&broker, &asking).await?;
            expect_that!(queried.status(), eq(StatusCode::OK), "{attrs}");
            expect_that!(queried.body(), json_count("$", 0), "{attrs}");
            expect_that!(retrieved.status(), eq(StatusCode::NOT_FOUND), "{attrs}");
        }
    }
    Ok(())
}
