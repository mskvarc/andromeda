//! An entity only the request for the latest listed instances finds is in the result of a split query once.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_equals},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    peer_role::PeerRole,
    raw_temporal,
    room_readings::{Reading, Room, WINDOW},
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo};

/// Pins: over Room 1, whose temperature broker B holds in the dataset b alone behind a registration listing that dataset,
/// and Room 2, whose temperature 20 broker A holds in the dataset a, Query Temporal Evolution under `splitEntities` with
/// attrs=temperature and the `datasetId` a counts 2 and answers Room 1 by `id` and `type` on the first page of limit=1 and
/// Room 2 with the 20 on the second, as `temporalValues` and as `aggregatedValues` avg, each with and without lastN=1
/// Clause: 5.7.4.4, 5.7.4.3, 5.12, 5.5.9
/// Recorded: a registration that lists another dataset alone has nothing to answer of the named one, and holds the
/// instance by which the listed Attribute selects the entity
#[gtest]
#[tokio::test]
async fn n_fed_tmp_7526_an_entity_only_its_latest_listed_instance_shows_is_answered_and_paged_once() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let (there, here) = (Room::of(&namespace, 1)?, Room::of(&namespace, 2)?);
    let (named, other) = (namespace.dataset_id("Dataset", "a")?, namespace.dataset_id("Dataset", "b")?);
    let broker_b = broker::client(BrokerRole::B)?;
    there.hold(&broker_b, &[Reading::new("temperature", 30, 9).within(&other)]).await?;
    here.hold(&broker, &[Reading::new("temperature", 20, 8).within(&named)]).await?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(there.entity_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .dataset_ids([other])
        .operations([DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?);
    let named = named.to_string();
    let mut selecting = WINDOW.to_vec();
    selecting.extend([
        ("type", there.entity_type.as_str()),
        ("attrs", "temperature"),
        ("datasetId", &named),
        ("splitEntities", "true"),
        ("count", "true"),
        ("limit", "1"),
    ]);
    let representations: [(&[(&str, &str)], &str); 2] = [
        (&[("format", "temporalValues")], "values"),
        (&[("format", "aggregatedValues"), ("aggrMethods", "avg")], "avg"),
    ];
    for (representation, member) in representations {
        for last_n in [&[][..], &[("lastN", "1")]] {
            for (offset, room, value) in [("0", &there, None), ("1", &here, Some(20))] {
                let asking = [selecting.as_slice(), representation, last_n, &[("offset", offset)]].concat();
                let answer = raw_temporal::query(&broker, &asking).await?;
                expect_that!(answer.status(), eq(StatusCode::OK), "{asking:?}");
                expect_that!(answer.headers().get("ngsild-results-count"), some(eq("2")), "{asking:?}");
                expect_that!(answer.body(), json_count("$", 1), "{asking:?}");
                expect_that!(answer.body(), json_equals("$[0].id", room.id.to_string()), "{asking:?}");
                expect_that!(answer.body(), json_equals("$[0].type", room.entity_type.to_string()), "{asking:?}");
                match value {
                    Some(value) => expect_that!(answer.body(), json_equals(&format!("$[0].temperature.{member}[0][0]"), value), "{asking:?}"),
                    None => expect_that!(answer.body(), json_absent("$[0].temperature"), "{asking:?}"),
                }
            }
        }
    }
    Ok(())
}
