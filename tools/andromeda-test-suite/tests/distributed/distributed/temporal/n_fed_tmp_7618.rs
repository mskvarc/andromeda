//! A lastN over modifiedAt counts the versions that stand once two brokers' histories are merged.

use andromeda_test_suite::{
    body_json::{json_count, json_equals},
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    room_readings::Room,
    shared_averages::numbered_rooms_at,
    shared_instance::HeldTemperatures,
};
use googletest::prelude::*;
use http::StatusCode;

/// Pins: one broker holds a temperature of 1 observed at 20:00 and then takes in one of 2 observed at 12:00, and another
/// takes in an earlier version of the first last, a 3 observed at 10:00. Whichever of the two broker A is, the aggregate
/// of the last instance on `modifiedAt` is of the 2: the 3 is modified later, and the 1 stands in place of it
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5.3
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7618_the_last_modified_instance_is_counted_among_the_versions_that_stand() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let holders: [(&BrokerClient, &BrokerClient); 2] = [(&broker, &broker_b), (&broker_b, &broker)];
    for (current, outdated) in holders {
        let namespace = Namespace::fresh();
        let room = Room::of(&namespace, 1)?;
        HeldTemperatures::default().shared(&namespace, 1, 20)?.hold(current, &room).await?;
        HeldTemperatures::default().at(2, 12)?.hold(current, &room).await?;
        HeldTemperatures::default().shared(&namespace, 3, 10)?.hold(outdated, &room).await?;
        // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
        broker
            .registrations()
            .register(&numbered_rooms_at(&namespace, 1, broker::peer(PeerRole::B)?, None)?)
            .send()
            .await?;
        let last_modified = [
            ("timerel", "after"),
            ("timeAt", "2020-01-01T00:00:00Z"),
            ("timeproperty", "modifiedAt"),
            ("lastN", "1"),
            ("format", "aggregatedValues"),
            ("aggrMethods", "max,totalCount"),
        ];
        for (answer, path) in room.read(&broker, &last_modified).await? {
            expect_that!(answer.status(), eq(StatusCode::OK), "{path}");
            for (method, value) in [("max", 2), ("totalCount", 1)] {
                let periods = format!("{path}.temperature.{method}");
                expect_that!(answer.body(), json_count(&periods, 1), "{path}");
                expect_that!(answer.body(), json_equals(&format!("{periods}[0][0]"), value), "{path}");
            }
        }
    }
    Ok(())
}
