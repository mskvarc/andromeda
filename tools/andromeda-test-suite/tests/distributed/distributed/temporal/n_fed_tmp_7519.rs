//! An entity a source holds in another dataset than the query names stays in the result without its instances.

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

/// Pins: over Room 1, whose temperature broker B holds by default alone, and Room 2, whose temperature 21 it holds in
/// the dataset a beside a later 30 by default, Query Temporal Evolution naming the `datasetId` a answers and counts both,
/// Room 1 without a temperature and Room 2 with the 21, as `temporalValues`, as `aggregatedValues` avg and under
/// lastN=1, under `splitEntities` with and without attrs=temperature, and without `splitEntities`
/// Clause: 5.7.4.4, 4.5.5
/// Recorded: step S8 removes the Attributes without an instance of a named dataset and never the entity, at the source as
/// here
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7519_an_entity_of_another_dataset_at_a_source_stays_without_its_instances() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let temperature = |value, hour| Reading::new("temperature", value, hour);
    let other = Room::of(&namespace, 1)?;
    other.hold(&broker_b, &[temperature(20, 8)]).await?;
    let named = Room::of(&namespace, 2)?;
    named.hold(&broker_b, &[temperature(21, 8).within(&dataset), temperature(30, 9)]).await?;
    broker
        .registrations()
        .register(&rooms_at(&namespace, broker::peer(PeerRole::B)?, None)?)
        .send()
        .await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let dataset_text = namespace.urn_text("Dataset", "a");
    let mut selecting = WINDOW.to_vec();
    selecting.extend([("type", other.entity_type.as_str()), ("datasetId", &dataset_text), ("count", "true")]);
    let representations: [(&[(&str, &str)], &str); 3] = [
        (&[("format", "temporalValues")], "values[0][0]"),
        (&[("format", "temporalValues"), ("lastN", "1")], "values[0][0]"),
        (&[("format", "aggregatedValues"), ("aggrMethods", "avg")], "avg[0][0]"),
    ];
    for (representation, value) in representations {
        for selecting_by in [
            &[("splitEntities", "true")][..],
            &[("splitEntities", "true"), ("attrs", "temperature")],
            &[("splitEntities", "false")],
        ] {
            let asking = [selecting.as_slice(), representation, selecting_by].concat();
            let answer = raw_temporal::query(&broker, &asking).await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
            expect_that!(answer.headers().get("ngsild-results-count"), some(eq("2")), "{asking:?}");
            expect_that!(answer.body(), json_count("$", 2), "{asking:?}");
            expect_that!(answer.body(), json_equals("$[0].id", other.id.to_string()), "{asking:?}");
            expect_that!(answer.body(), json_absent("$[0].temperature"), "{asking:?}");
            expect_that!(answer.body(), json_equals("$[1].id", named.id.to_string()), "{asking:?}");
            expect_that!(answer.body(), json_equals(&format!("$[1].temperature.{value}"), 21), "{asking:?}");
        }
    }
    Ok(())
}
