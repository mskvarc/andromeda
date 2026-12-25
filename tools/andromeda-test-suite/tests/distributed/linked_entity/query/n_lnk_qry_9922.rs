//! A join nests an Entity only a Context Source holds under the Relationships that declare it.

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

/// Pins: over two Sensors stored here, a Room broker B alone holds and a Hall stored here, where both Sensors name Room and
/// Hall in `near` and `within` without an `objectType` and Sensor 2 names the Room in `room` with one, Query Entities with
/// join inline nests the Room in `room` alone and the Hall in `within` of both, with `splitEntities` true and false. Join
/// flat lists the Room and the Hall once. Retrieve Entity of Sensor 2 nests alike
/// Clause: 4.5.23.1, 4.5.23.2, 4.5.23.3, 5.7.1.5, 5.7.2.5
/// Recorded: clause 4.5.23.1 has "Only Relationships targeting a locally stored Entity or Relationships annotated with an
/// `objectType`" be retrievable, so each Relationship is decided for itself
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9922_an_entity_a_source_alone_holds_is_nested_where_it_is_declared() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let (room_id, hall_id) = (namespace.urn("Room", 1)?, namespace.urn("Hall", 1)?);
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
        .property("level", 0)
        .build()?;
    let sensor = |n: u8| -> Result<_> {
        Ok(Entity::builder()
            .id(namespace.urn("Sensor", n)?)
            .entity_type(sensor_type.clone())
            .relationship("near", Relationship::builder(room_id.clone()))
            .relationship("within", Relationship::builder(hall_id.clone())))
    };
    let declaring = Relationship::builder(room_id.clone()).object_type(VocabTerm::from(&room_type));
    let sensors = [sensor(1)?.build()?, sensor(2)?.relationship("room", declaring).build()?];
    let [first, second] = &sensors;
    broker.entities().batch_create(&[first.clone(), second.clone(), hall]).send().await?.done()?;

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        let query = |join| entities.query().entity_type(&sensor_type).join(join).split_entities(splitting);
        let page = query(Join::Inline).join_level(1).send().await?;
        expect_that!(page.items(), len(eq(2)), "{splitting:?}");
        for entity in page.items() {
            let way = format!("{splitting:?} {}", entity.id);
            expect_that!(linked_entities(entity, &["near"]), is_empty(), "{way}");
            expect_that!(linked_entities(entity, &["within"]), len(eq(1)), "{way}");
            let rooms = usize::from(entity.id == second.id);
            expect_that!(linked_entities(entity, &["room"]), len(eq(rooms)), "{way}");
        }
        let page = query(Join::Flat).join_level(1).send().await?;
        let linked: Vec<_> = page
            .items()
            .iter()
            .map(|entity| entity.id.clone())
            .filter(|id| *id == room_id || *id == hall_id)
            .collect();
        expect_that!(linked, unordered_elements_are![eq(&room_id), eq(&hall_id)], "{splitting:?}");
    }
    let retrieved = entities.retrieve(&second.id).join(InlineJoin::Inline).join_level(1.try_into()?).send().await?;
    for (relationship, nested) in [("near", 0), ("within", 1), ("room", 1)] {
        expect_that!(linked_entities(retrieved.body(), &[relationship]), len(eq(nested)), "{relationship}");
    }
    Ok(())
}
