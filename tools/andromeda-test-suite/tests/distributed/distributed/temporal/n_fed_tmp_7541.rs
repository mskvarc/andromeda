//! An entity held in other datasets than the named one is retrieved by its id and type, whoever holds it.

use andromeda_test_suite::{
    body_json::{json_absent, json_equals},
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

/// Pins: over a temperature in the dataset a of Room 1, which the broker holds, of Room 2, which broker B holds, and of Room
/// 3, which each holds one of, Retrieve and Query Temporal Evolution with the `datasetId` b answer 200 with the `id` and the
/// `type` of the Room and no temperature, in the normalized representation, as `temporalValues` and as `aggregatedValues`.
/// From an hour past the temperature broker B holds of Room 2, the retrieval answers 404
/// Clause: 5.7.3.4, 5.7.4.4, 4.5.5.1
/// Recorded: a retrieval removes an entity whose time series "does not include data corresponding to the temporal query
/// interval" and, of one that has some, "the complete Attribute" where no instance has the named `datasetId`
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7541_an_entity_of_another_dataset_is_retrieved_by_its_id_and_type() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let (held, named) = (namespace.dataset_id("Dataset", "a")?, namespace.dataset_id("Dataset", "b")?.to_string());
    let rooms = [Room::of(&namespace, 1)?, Room::of(&namespace, 2)?, Room::of(&namespace, 3)?];
    let temperature = |hour| [Reading::new("temperature", 21, hour).within(&held)];
    rooms[0].hold(&broker, &temperature(8)).await?;
    rooms[1].hold(&broker_b, &temperature(8)).await?;
    rooms[2].hold(&broker, &temperature(8)).await?;
    rooms[2].hold(&broker_b, &temperature(9)).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let representations: [&[(&str, &str)]; 3] = [
        &[],
        &[("format", "temporalValues")],
        &[("format", "aggregatedValues"), ("aggrMethods", "max,totalCount")],
    ];
    let dataset = [("datasetId", named.as_str())];
    for representation in representations {
        for room in &rooms {
            let asking = [WINDOW.as_slice(), &dataset, representation].concat();
            for (answer, path) in room.read(&broker, &asking).await? {
                expect_that!(answer.status(), eq(StatusCode::OK), "{path} {} {asking:?}", room.id);
                expect_that!(answer.body(), json_equals(&format!("{path}.id"), room.id.to_string()), "{path} {asking:?}");
                expect_that!(
                    answer.body(),
                    json_equals(&format!("{path}.type"), room.entity_type.to_string()),
                    "{path} {asking:?}"
                );
                expect_that!(answer.body(), json_absent(&format!("{path}.temperature")), "{path} {asking:?}");
            }
        }
        let later = [("timerel", "after"), ("timeAt", "2026-11-06T09:00:00Z")];
        let asking = [later.as_slice(), &dataset, representation].concat();
        let answer = raw_temporal::retrieve(&broker, &rooms[1].id, &asking).await?;
        expect_that!(answer.status(), eq(StatusCode::NOT_FOUND), "{asking:?}");
    }
    Ok(())
}
