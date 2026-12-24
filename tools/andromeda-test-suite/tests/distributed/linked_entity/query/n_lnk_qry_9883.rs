//! A hop of q to a linked Entity held whole by a Context Source reads it as the Relationship leading to it names it.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, Input, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over one registration of broker B for the temperature of Rooms and the humidity of Halls, and one Place that B
/// alone holds as both, Query Entities with `splitEntities` false answers and counts Sensor 1, which names the Place as a
/// Room, by its temperature and Sensor 2, which names it as a Hall, by its humidity, with a q that asks for one of the two
/// and with one that asks for either
/// Clause: 4.3.6.7, 4.5.23.1, 4.9, 5.12, 5.7.2.4, 6.3.13
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9883_each_hop_reads_a_whole_linked_entity_as_its_relationship_names_it() -> Result<()> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let namespace = Namespace::fresh();
    let (sensor_type, room_type, hall_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?, namespace.entity_type("Hall")?);
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([
            RegistrationInfo::builder()
                .entities([EntityInfo::new(room_type.clone())])
                .property_names(["temperature"])
                .build()?,
            RegistrationInfo::builder()
                .entities([EntityInfo::new(hall_type.clone())])
                .property_names(["humidity"])
                .build()?,
        ])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let place = Entity::builder()
        .id(namespace.urn("Place", 1)?)
        .entity_type(vec![room_type.clone(), hall_type.clone()])
        .property("temperature", 35)
        .property("humidity", 60)
        .build()?;
    broker_b.entities().batch_create(&[place]).send().await?.done()?;
    let sensor = |n: u8, name: &str, object_type| -> Result<Entity<Input>> {
        let relationship = Relationship::builder(namespace.urn("Place", 1)?).object_type(VocabTerm::from(object_type));
        Ok(Entity::builder()
            .id(namespace.urn("Sensor", n)?)
            .entity_type(sensor_type.clone())
            .relationship(name, relationship)
            .build()?)
    };
    broker
        .entities()
        .batch_create(&[sensor(1, "room", &room_type)?, sensor(2, "floor", &hall_type)?])
        .send()
        .await?
        .done()?;
    let warm = || q::attr("room").linked("temperature").gt(30);
    let humid = || q::attr("floor").linked("humidity").gt(50);
    for (index, (q, selected)) in [(warm(), vec![1]), (humid(), vec![2]), (warm().or(humid()), vec![1, 2])]
        .into_iter()
        .enumerate()
    {
        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&sensor_type)
            .q(q)
            .join(Join::Inline)
            .split_entities(EntitySplitting::Whole)
            .count(ResultsCount::Include)
            .send()
            .await?;
        let expected = selected.iter().map(|n| Ok(namespace.urn("Sensor", n)?)).collect::<Result<Vec<_>>>()?;
        let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
        expect_that!(page.total(), some(eq(u64::try_from(expected.len())?)), "filter {index}");
        expect_that!(answered, container_eq(expected), "filter {index}");
    }
    Ok(())
}
