//! An attribute a source holds in another dataset selects the entity of a split query.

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

/// Pins: under `splitEntities`, attrs=temperature and the `datasetId` a, Query Temporal Evolution as `temporalValues` and
/// as `aggregatedValues` avg answers the Rooms 1, 2, 4 and 5 and counts 4: Room 1, whose temperature broker B holds by
/// default alone, without one, Room 2 with the 21 broker B holds in a, Room 4 with the 24 broker B holds in a beside the
/// default broker A holds, and Room 5, whose temperature broker B holds by default and broker A none of, without one. Room
/// 3, whose humidity broker B holds in a, is not answered
/// Clause: 5.7.4.4, 5.7.4.3, 4.5.5
/// Recorded: step S1 asks an entity for an instance of a named Attribute, and step S8 keeps the instances of the named
/// datasets once the entities are selected and removes Attributes, never the entity
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7509_an_attribute_a_source_holds_in_another_dataset_selects_the_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let (temperature, humidity) = (|value| Reading::new("temperature", value, 8), |value| Reading::new("humidity", value, 8));
    for (holder, number, readings) in [
        (&broker_b, 1, vec![temperature(1), humidity(40).within(&dataset)]),
        (&broker_b, 2, vec![temperature(2), temperature(21).within(&dataset)]),
        (&broker_b, 3, vec![humidity(40).within(&dataset)]),
        (&broker, 4, vec![temperature(4)]),
        (&broker_b, 4, vec![temperature(24).within(&dataset)]),
        (&broker, 5, vec![humidity(40).within(&dataset)]),
        (&broker_b, 5, vec![temperature(5)]),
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
    let dataset_text = namespace.urn_text("Dataset", "a");
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", room_type.as_str()),
        ("attrs", "temperature"),
        ("datasetId", &dataset_text),
        ("splitEntities", "true"),
        ("count", "true"),
    ]);
    for (representation, value) in [
        (vec![("format", "temporalValues")], "values[0][0]"),
        (vec![("format", "aggregatedValues"), ("aggrMethods", "avg")], "avg[0][0]"),
    ] {
        let answer = raw_temporal::query(&broker, &[selecting.clone(), representation].concat()).await?;
        expect_that!(answer.status(), eq(StatusCode::OK), "{value}");
        expect_that!(answer.headers().get("ngsild-results-count"), some(eq("4")), "{value}");
        expect_that!(answer.body(), json_count("$", 4), "{value}");
        for (index, (number, held)) in [(1, None), (2, Some(21)), (4, Some(24)), (5, None)].into_iter().enumerate() {
            let room = format!("$[{index}]");
            expect_that!(answer.body(), json_equals(&format!("{room}.id"), namespace.urn_text("Room", number)), "{value}");
            expect_that!(answer.body(), json_absent(&format!("{room}.humidity")), "{value}");
            match held {
                Some(held) => expect_that!(answer.body(), json_equals(&format!("{room}.temperature.{value}"), held), "{value}"),
                None => expect_that!(answer.body(), json_absent(&format!("{room}.temperature")), "{value}"),
            }
        }
    }
    Ok(())
}
