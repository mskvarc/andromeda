//! An aggregate is of the later version of an instance two brokers hold.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    cleanup::Cleanup,
    listed_and_counted::{listed_and_counted, queried_and_counted},
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::{Room, WINDOW},
    shared_averages::numbered_rooms_at,
    shared_instance::HeldTemperatures,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: two brokers hold one temperature of a Room under one `instanceId`, one of them as 1, observed at 08:00, and the
/// other as 2, observed at 20:00, whichever of them has it later, and whether broker A is one of the two or reaches both
/// through an inclusive registration each. Retrieve and Query Temporal Evolution, with `splitEntities` and without, list
/// the 2 alone, and as `aggregatedValues` answer a max of 2 and a `totalCount` of 1 over the period from 00:00 to 20:00.
/// Where both observed it at 08:00, they list and aggregate the one modified later
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5.3, 4.5.7
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7600_an_aggregate_is_of_the_later_version_two_brokers_hold() -> Result<()> {
    let broker = broker::front()?;
    let (broker_b, broker_c) = (broker::client(BrokerRole::B)?, broker::client(BrokerRole::C)?);
    let (earlier, later) = ((1, 8), (2, 20));
    let holders: [(&BrokerClient, &BrokerClient); 2] = [(&broker, &broker_b), (&broker_b, &broker_c)];
    for (first, second) in holders {
        // Both observed at 08:00, the second writes last, so its version is the one modified later.
        for (at_first, at_second, end) in [(earlier, later, "20"), (later, earlier, "20"), (earlier, (2, 8), "08")] {
            let namespace = Namespace::fresh();
            let room = Room::of(&namespace, 1)?;
            for (holder, (value, hour)) in [(first, at_first), (second, at_second)] {
                HeldTemperatures::default().shared(&namespace, value, hour)?.hold(holder, &room).await?;
            }
            // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
            // cooldown that opens there holds back a later test's registration naming the same endpoint.
            let _registration_cleanup = Cleanup::of(&broker)
                .registration(&namespace.registration_id(1)?)
                .registration(&namespace.registration_id(2)?);
            for (number, peer) in [(1, PeerRole::B), (2, PeerRole::C)] {
                broker
                    .registrations()
                    .register(&numbered_rooms_at(&namespace, number, broker::peer(peer)?, None)?)
                    .send()
                    .await?;
            }
            let versions = format!("{at_first:?} and {at_second:?}");
            expect_that!(listed_and_counted(&broker, &room, &WINDOW).await?, elements_are![eq(&2)], "{versions}");
            let split = [WINDOW.as_slice(), &[("splitEntities", "true")]].concat();
            expect_that!(queried_and_counted(&broker, &room, &split).await?, elements_are![eq(&2)], "{versions}");

            let aggregated = [("format", "aggregatedValues"), ("aggrMethods", "max,totalCount")];
            for (answer, path) in room.read(&broker, &[WINDOW.as_slice(), &aggregated].concat()).await? {
                expect_that!(answer.status(), eq(StatusCode::OK), "{path} over {versions}");
                for (method, value) in [("max", 2), ("totalCount", 1)] {
                    let periods = format!("{path}.temperature.{method}");
                    expect_that!(answer.body(), json_count(&periods, 1), "{path} over {versions}");
                    expect_that!(answer.body(), json_equals(&format!("{periods}[0][0]"), value), "{path} over {versions}");
                    expect_that!(answer.body(), json_equals(&format!("{periods}[0][1]"), "2026-11-06T00:00:00Z"), "{path}");
                    let closing = format!("2026-11-06T{end}:00:00Z");
                    expect_that!(
                        answer.body(),
                        json_equals(&format!("{periods}[0][2]"), closing.as_str()),
                        "{path} over {versions}"
                    );
                }
            }
        }
    }
    Ok(())
}
