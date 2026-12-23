//! A projection leaves an Entity unanswered where its Attribute stands in another dataset, whatever an auxiliary source has.

use andromeda_test_suite::{
    body_json::{json_absent, json_count, json_exists},
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    raw_call::{call, target},
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{Entity, Property},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over a Room the broker holds with a level in the dataset a, and an auxiliary registration of broker C, which holds
/// a level and a note of it in the dataset b, Retrieve Entity with the `datasetId` b answers 404 and Query Entities an
/// empty array and a count of 0 under pick level and under omit id, type and note, the query with `splitEntities` true
/// and false. Under pick level and note both answer the note and no level
/// Clause: 4.3.6.2, 5.7.1.4, 5.7.1.5, 5.7.2.4, 5.7.2.5, 4.21
/// Recorded: auxiliary data is added "only when an Attribute is not present in any of the Attribute data received
/// elsewhere", and the projection reduces the merged Entity, so the level of the auxiliary source is never answered
/// Tenant: private (a retrieval names no type, so a registration of another test without an id pattern matches it too,
/// and its source could hold the level the auxiliary one has)
#[gtest]
#[tokio::test]
async fn n_fed_mod_9871_a_projection_answers_no_auxiliary_attribute_held_here_in_another_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let broker_c = broker::client(BrokerRole::C)?;
    let room_type = namespace.entity_type("Room")?;
    let (held, named) = (namespace.dataset_id("Dataset", "a")?, namespace.dataset_id("Dataset", "b")?);
    let room_id = namespace.urn("Room", 1)?;
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("level", Property::builder(1).dataset_id(held))
        .build()?;
    broker.entities().create(&room).send().await?.done()?;
    let supplement = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("level", Property::builder(2).dataset_id(named.clone()))
        .property("note", Property::builder("blue").dataset_id(named.clone()))
        .build()?;
    broker_c.entities().create(&supplement).send().await?.done()?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::C)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Auxiliary)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);

    let (kind, dataset) = (room_type.to_string(), named.to_string());
    let accept = [("Accept", "application/json")];
    let retrieving = format!("entities/{room_id}");
    for (list, noted) in [(("pick", "level"), false), (("omit", "id,type,note"), false), (("pick", "level,note"), true)] {
        let asking = [("datasetId", dataset.as_str()), list];
        let retrieved = call(&broker, Method::GET, &target(&retrieving, &asking), &accept, None).await?;
        if noted {
            expect_that!(retrieved.status(), eq(StatusCode::OK), "{list:?}");
            expect_that!(retrieved.body(), json_exists("$.note"), "{list:?}");
            expect_that!(retrieved.body(), json_absent("$.level"), "{list:?}");
        } else {
            expect_that!(retrieved.status(), eq(StatusCode::NOT_FOUND), "{list:?}");
        }
        for split in ["true", "false"] {
            let querying = [asking.as_slice(), &[("type", kind.as_str()), ("count", "true"), ("splitEntities", split)]].concat();
            let queried = call(&broker, Method::GET, &target("entities", &querying), &accept, None).await?;
            expect_that!(queried.status(), eq(StatusCode::OK), "{querying:?}");
            let total = queried.headers().get("ngsild-results-count").map(|count| count.to_str()).transpose()?;
            expect_that!(total, some(eq(if noted { "1" } else { "0" })), "{querying:?}");
            if noted {
                expect_that!(queried.body(), json_exists("$[0].note"), "{querying:?}");
                expect_that!(queried.body(), json_absent("$[0].level"), "{querying:?}");
            } else {
                expect_that!(queried.body(), json_count("$", 0), "{querying:?}");
            }
        }
    }
    Ok(())
}
