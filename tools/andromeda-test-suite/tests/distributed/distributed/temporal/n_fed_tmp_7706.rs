//! An aggregated page under `lastN` counts no more of an Attribute a source holds than the pages before left it owed.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Reading, Room},
    shared_averages::rooms_at,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: broker B holds a Room with a temperature at every hour from 01:00 to 09:00 and a humidity at 01:00, 02:00 and
/// 03:00. Broker A, which holds nothing of it, is asked for the page before 08:00 of a Retrieve that owes one temperature
/// and three humidities, as `aggregatedValues` totalCount and max over the whole range. It counts one temperature, the
/// one of 07:00, and three humidities
/// Clause: 4.5.19, 5.7.3.4, Table 6.19.3.1-1
/// Recorded: "Only the last n Attribute instances (under the concerned time interval) shall be retrieved", for each
/// Attribute, whichever broker holds them
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7706_an_aggregated_page_counts_no_more_than_each_attribute_is_owed() -> Result<()> {
    let namespace = Namespace::fresh();
    // A Retrieve names no type, so in a shared tenant the registrations of other tests would be asked too.
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let source = broker::client(BrokerRole::B)?;
    let room = Room::of(&namespace, 1)?;
    let temperatures = (1..=9).map(|hour| Reading::new("temperature", i64::from(hour), hour));
    let humidities = (1..=3).map(|hour| Reading::new("humidity", 40 + i64::from(hour), hour));
    room.hold(&source, &temperatures.chain(humidities).collect::<Vec<_>>()).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let asking = [
        ("timerel", "before"),
        ("timeAt", "2026-11-06T08:00:00Z"),
        ("lastN", "3"),
        ("pageLastN", "3 humidity|1 temperature"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "totalCount,max"),
    ];
    let page = raw_temporal::retrieve(&broker, &room.id, &asking).await?;
    expect_that!(page.status(), eq(StatusCode::OK));
    for (member, value) in [
        ("$.temperature.totalCount[0][0]", 1),
        ("$.temperature.max[0][0]", 7),
        ("$.humidity.totalCount[0][0]", 3),
        ("$.humidity.max[0][0]", 43),
    ] {
        expect_that!(page.body(), json_equals(member, value));
    }
    Ok(())
}
