//! A join shows an Entity of a Context Source where a deeper Relationship declares it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    linked_entity::linked_entities,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::InlineJoin},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over a Room broker B alone holds, a Sensor that names it in `near` without an `objectType` and names a Hall in
/// `hall`, and that Hall, stored here, which names the Room in `room` with one, Query Entities of the Sensor with join
/// inline and `joinLevel` 2 nests the Room in the Hall and not in the Sensor, with `splitEntities` true and false, and
/// Retrieve Entity nests alike
/// Clause: 4.5.23.1, 4.5.23.2, 5.7.1.5, 5.7.2.5
/// Recorded: clause 4.5.23.1 decides for each Relationship, so one that does not retrieve the Room keeps no other from it
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9925_an_entity_named_without_its_type_is_shown_where_a_deeper_level_declares_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let [sensor_id, hall_id, room_id] = [namespace.urn("Sensor", 1)?, namespace.urn("Hall", 1)?, namespace.urn("Room", 1)?];
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    broker_b.entities().create(&room).send().await?.done()?;
    let hall = Entity::builder()
        .id(hall_id.clone())
        .entity_type(namespace.entity_type("Hall")?)
        .relationship("room", Relationship::builder(room_id.clone()).object_type(VocabTerm::from(&room_type)))
        .build()?;
    let sensor = Entity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .relationship("near", Relationship::builder(room_id))
        .relationship("hall", Relationship::builder(hall_id))
        .build()?;
    broker.entities().batch_create(&[sensor, hall]).send().await?.done()?;

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let page = entities
            .query()
            .entity_type(&sensor_type)
            .join(Join::Inline)
            .join_level(2)
            .split_entities(splitting)
            .send()
            .await?;
        let shown = page.items().first().or_fail()?;
        expect_that!(linked_entities(shown, &["hall", "room"]), len(eq(1)), "{splitting:?}");
        expect_that!(linked_entities(shown, &["near"]), is_empty(), "{splitting:?}");
    }
    let retrieved = entities.retrieve(&sensor_id).join(InlineJoin::Inline).join_level(2.try_into()?).send().await?;
    expect_that!(linked_entities(retrieved.body(), &["hall", "room"]), len(eq(1)));
    expect_that!(linked_entities(retrieved.body(), &["near"]), is_empty());
    Ok(())
}
