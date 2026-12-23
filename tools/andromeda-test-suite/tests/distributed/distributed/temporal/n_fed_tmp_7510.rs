//! The filters of a split query read what a source holds in every dataset.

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

/// Pins: under `splitEntities`, attrs=temperature, the `datasetId` a and q=humidity==40, Query Temporal Evolution answers
/// Room 1, whose humidity 40 broker B holds by default, with the temperatures 1, 3, 2, 4 broker A and broker B hold in
/// a, with the latest two of them under lastN=2, and as `aggregatedValues` with the sum 10 of four and, under
/// lastN=2, 6 of two
/// Clause: 5.7.4.4, 4.5.5, 4.5.19
/// Recorded: the filters are removed before forwarding and applied to the aggregated entities, and the instances of the
/// named datasets are kept afterwards (steps S5 to S8), so `lastN` counts those alone
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7510_the_filters_of_a_split_query_read_every_dataset_of_a_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    let room = Room::of(&namespace, 1)?;
    let here = [temperature(1, 8).within(&dataset), temperature(2, 10).within(&dataset), temperature(9, 11)];
    room.hold(&broker, &here).await?;
    let there = [
        temperature(3, 9).within(&dataset),
        temperature(4, 12).within(&dataset),
        temperature(8, 13),
        Reading::new("humidity", 40, 8),
    ];
    room.hold(&broker_b, &there).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let room_type = namespace.entity_type("Room")?;
    let dataset_text = namespace.urn_text("Dataset", "a");
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", room_type.as_str()),
        ("attrs", "temperature"),
        ("datasetId", &dataset_text),
        ("q", "humidity==40"),
        ("splitEntities", "true"),
    ]);
    let values = ("format", "temporalValues");
    for (representation, expected) in [(vec![values], vec![1, 3, 2, 4]), (vec![values, ("lastN", "2")], vec![2, 4])] {
        let answer = raw_temporal::query(&broker, &[selecting.clone(), representation].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{expected:?}");
        expect_that!(answer.body(), json_count("$[0].temperature.values", expected.len()), "{expected:?}");
        for (index, value) in expected.iter().enumerate() {
            expect_that!(
                answer.body(),
                json_equals(&format!("$[0].temperature.values[{index}][0]"), *value),
                "{expected:?}"
            );
        }
    }
    let aggregates = [("format", "aggregatedValues"), ("aggrMethods", "sum,totalCount")];
    for (last_n, sum, count) in [(None, 10, 4), (Some(("lastN", "2")), 6, 2)] {
        let mut asking = [selecting.as_slice(), &aggregates].concat();
        asking.extend(last_n);
        let answer = raw_temporal::query(&broker, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{last_n:?}");
        expect_that!(answer.body(), json_equals("$[0].temperature.sum[0][0]", sum), "{last_n:?}");
        expect_that!(answer.body(), json_equals("$[0].temperature.totalCount[0][0]", count), "{last_n:?}");
    }
    Ok(())
}
