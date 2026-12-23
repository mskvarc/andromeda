//! An auxiliary source adds no Attribute the Entity has in another dataset than the named one.

use andromeda_test_suite::{
    body_json::{json_absent, json_exists},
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

/// Pins: over Room 1, which the broker holds, and Room 2, which broker B holds under an inclusive registration, each with a
/// level in the dataset b, and an auxiliary registration of broker C, which holds a level in the dataset a and a note of
/// both, Retrieve and Query Entities with the `datasetId`s a and `@none` answer the note and no level, the query with
/// `splitEntities` true and false
/// Clause: 4.3.6.2, 5.7.1.4, 5.7.2.4, 4.5.5.1
/// Recorded: auxiliary data is added "only when an Attribute is not present in any of the Attribute data received
/// elsewhere", and the `datasetId` narrows the instances of the merged Entity
/// Tenant: private (a retrieval names no type, so a registration of another test without an id pattern matches it too,
/// and its source could hold the level the auxiliary one has)
#[gtest]
#[tokio::test]
async fn n_fed_mod_9865_an_auxiliary_source_adds_no_attribute_held_in_another_dataset() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::private_tenant(&broker::front()?, &namespace).await?;
    let (broker_b, broker_c) = (broker::client(BrokerRole::B)?, broker::client(BrokerRole::C)?);
    let room_type = namespace.entity_type("Room")?;
    let (held, named) = (namespace.dataset_id("Dataset", "b")?, namespace.dataset_id("Dataset", "a")?);
    let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?];
    for (id, holder) in [(&rooms[0], &broker), (&rooms[1], &broker_b)] {
        let room = Entity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("level", Property::builder(1).dataset_id(held.clone()))
            .build()?;
        holder.entities().create(&room).send().await?.done()?;
        let supplement = Entity::builder()
            .id(id.clone())
            .entity_type(room_type.clone())
            .property("level", Property::builder(2).dataset_id(named.clone()))
            .property("note", "blue")
            .build()?;
        broker_c.entities().create(&supplement).send().await?.done()?;
    }
    let mut cleanup = Cleanup::of(&broker);
    for (number, peer, mode) in [(1, PeerRole::B, RegistrationMode::Inclusive), (2, PeerRole::C, RegistrationMode::Auxiliary)] {
        let registration_id = namespace.registration_id(number)?;
        let registration = CSourceRegistration::builder(broker::peer(peer)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
                .build()?])
            .mode(mode)
            .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        cleanup = cleanup.registration(&registration_id);
    }
    let _cleanup = cleanup;

    let datasets = format!("{named},@none");
    let kind = room_type.to_string();
    for room in &rooms {
        let id = room.to_string();
        let query = [("type", kind.as_str()), ("id", id.as_str()), ("datasetId", datasets.as_str())];
        for (path, asking, at) in [
            (format!("entities/{room}"), vec![query[2]], "$"),
            ("entities".to_owned(), query.to_vec(), "$[0]"),
            ("entities".to_owned(), [query.as_slice(), &[("splitEntities", "true")]].concat(), "$[0]"),
            ("entities".to_owned(), [query.as_slice(), &[("splitEntities", "false")]].concat(), "$[0]"),
        ] {
            let answer = call(&broker, Method::GET, &target(&path, &asking), &[("Accept", "application/json")], None).await?;
            expect_that!(answer.status(), eq(StatusCode::OK), "{path} {asking:?}");
            expect_that!(answer.body(), json_exists(&format!("{at}.note")), "{path} {asking:?}");
            expect_that!(answer.body(), json_absent(&format!("{at}.level")), "{path} {asking:?}");
        }
    }
    Ok(())
}
