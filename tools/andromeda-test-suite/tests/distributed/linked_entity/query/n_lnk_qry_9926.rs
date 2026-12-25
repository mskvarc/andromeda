//! A join shows the whole of an Entity whose Context Source is registered for the retrieval of a part.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    linked_entity::linked_entities,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over a Room with a capacity and a temperature broker B alone holds, registered for the capacity of Rooms with
/// `retrieveEntity` alone and for Rooms with `queryEntity` alone, Query Entities of a Sensor in it with join inline and
/// `splitEntities` false nests the Room with both
/// Clause: 4.3.6.1, 4.5.23.1, 4.5.23.2
/// Recorded: clause 4.3.6.1 narrows the retrieval to the capacity, so the other registration is what leads to the rest
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9926_a_join_shows_what_the_retrieval_of_a_part_leaves_out() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let (sensor_type, room_type, room_id) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?, namespace.urn("Room", 1)?);
    let rooms =
        || -> Result<_> { Ok(RegistrationInfo::builder().entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])) };
    let mut cleanups = Vec::new();
    for (n, information, operation) in [
        (1, rooms()?.property_names(["capacity"]).build()?, DistributedOperation::RetrieveEntity),
        (2, rooms()?.build()?, DistributedOperation::QueryEntity),
    ] {
        let registration_id = namespace.registration_id(n)?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([information])
            .mode(RegistrationMode::Inclusive)
            .operations([operation])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // The registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        cleanups.push(Cleanup::of(&broker).registration(&registration_id));
    }
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("capacity", 40)
        .property("temperature", 35)
        .build()?;
    broker_b.entities().create(&room).send().await?.done()?;
    let sensor = Entity::builder()
        .id(namespace.urn("Sensor", 1)?)
        .entity_type(sensor_type.clone())
        .relationship("room", Relationship::builder(room_id).object_type(VocabTerm::from(&room_type)))
        .build()?;
    broker.entities().create(&sensor).send().await?.done()?;

    let page = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&sensor_type)
        .join(Join::Inline)
        .join_level(1)
        .split_entities(EntitySplitting::Whole)
        .send()
        .await?;
    let rooms = linked_entities(page.items().first().or_fail()?, &["room"]);
    expect_that!(rooms, len(eq(1)));
    expect_that!(rooms, each(has_attribute("capacity", any_attribute().value(40))));
    expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(35))));
    Ok(())
}
