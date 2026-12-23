//! The whole-range period of an aggregate ends on the last instance of the dataset a split query names.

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

/// Pins: over Room 1, whose temperatures 20 at 08:00 and 22 at 12:00 broker B holds in the dataset a beside a 90 by
/// default at 14:00, Room 2, whose temperature 20 at 09:00 broker A and 22 at 11:00 broker B hold in a beside a 90 broker B
/// holds by default at 15:00, and Room 3, whose temperature broker B holds by default alone at 16:00, Query Temporal
/// Evolution as `aggregatedValues` avg and totalCount under `splitEntities` with attrs=temperature and the `datasetId` a
/// answers the average 21 of two over a period that ends at 12:00 for Room 1 and at 11:00 for Room 2, each selected by its
/// id, and Room 3 by `id` and `type`
/// Clause: 5.7.4.4, 4.5.19.1
/// Recorded: step S8 leaves the instances of the other dataset out before the aggregated values are made, so none of them
/// ends the period
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7525_a_whole_range_period_ends_on_the_last_instance_of_the_named_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let named = |value, hour| Reading::new("temperature", value, hour).within(&dataset);
    let default = |hour| Reading::new("temperature", 90, hour);
    for (holder, number, readings) in [
        (&broker_b, 1, vec![named(20, 8), named(22, 12), default(14)]),
        (&broker, 2, vec![named(20, 9)]),
        (&broker_b, 2, vec![named(22, 11), default(15)]),
        (&broker_b, 3, vec![default(16)]),
    ] {
        Room::of(&namespace, number)?.hold(holder, &readings).await?;
    }
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room_type = namespace.entity_type("Room")?;
    let dataset_text = dataset.to_string();
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", room_type.as_str()),
        ("attrs", "temperature"),
        ("datasetId", &dataset_text),
        ("splitEntities", "true"),
        ("format", "aggregatedValues"),
        ("aggrMethods", "avg,totalCount"),
    ]);
    for (number, end) in [(1, Some("2026-11-06T12:00:00Z")), (2, Some("2026-11-06T11:00:00Z")), (3, None)] {
        let id = namespace.urn_text("Room", number);
        let answer = raw_temporal::query(&broker, &[selecting.as_slice(), &[("id", id.as_str())]].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "Room {number}");
        expect_that!(answer.body(), json_count("$", 1), "Room {number}");
        expect_that!(answer.body(), json_equals("$[0].id", id.as_str()), "Room {number}");
        match end {
            Some(end) => {
                for (method, value) in [("avg", 21), ("totalCount", 2)] {
                    expect_that!(answer.body(), json_count(&format!("$[0].temperature.{method}"), 1), "Room {number}");
                    expect_that!(answer.body(), json_equals(&format!("$[0].temperature.{method}[0][0]"), value), "Room {number}");
                    expect_that!(answer.body(), json_equals(&format!("$[0].temperature.{method}[0][2]"), end), "Room {number}");
                }
            }
            None => expect_that!(answer.body(), json_absent("$[0].temperature"), "Room {number}"),
        }
    }
    Ok(())
}
