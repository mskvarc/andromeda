//! A linked Entity in parts gets from a Context Source what it is registered for, whatever is asked for beside it.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, Input, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Whether broker B answers a linking Entity too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sensors {
    /// The front broker holds every Sensor.
    Here,
    /// Broker B holds Sensor 9, in Place 1.
    AtBoth,
}

/// Places 1 and 2, each a Room and a Hall with a temperature of 20 and a humidity of 60, for broker B.
fn places(namespace: &Namespace) -> Result<Vec<Entity<Input>>> {
    let types = vec![namespace.entity_type("Room")?, namespace.entity_type("Hall")?];
    [1, 2]
        .map(|n| {
            Ok(Entity::builder()
                .id(namespace.urn("Place", n)?)
                .entity_type(types.clone())
                .property("temperature", 20)
                .property("humidity", 60)
                .build()?)
        })
        .into_iter()
        .collect()
}

/// Sensor `n`, whose Relationship `name` declares Place `place` to be of `object_type`.
fn sensor(namespace: &Namespace, n: u8, (name, place, object_type): (&str, u8, &str)) -> Result<Entity<Input>> {
    let object_type = namespace.entity_type(object_type)?;
    Ok(Entity::builder()
        .id(namespace.urn("Sensor", n)?)
        .entity_type(namespace.entity_type("Sensor")?)
        .relationship(
            name,
            Relationship::builder(namespace.urn("Place", place)?).object_type(VocabTerm::from(&object_type)),
        )
        .build()?)
}

/// Pins: over one registration of broker B for the temperature of Rooms and the humidity of Halls, and two Places B holds
/// as both, a q of Query Entities with `splitEntities` true judges Place 1, which its Relationship declares a Room, by the
/// temperature alone, and Place 2, which its Relationship declares a Hall, by the humidity alone, although a request for
/// one of them names the other. Each answer counts the Sensors it selects, whether every Sensor is stored here or broker B
/// holds one
/// Clause: 4.3.6.3, 4.3.6.7, 4.5.23.1, 5.2.10, 5.12, 5.7.2.4, 6.3.13
/// Recorded: an element of `information` registers its `propertyNames` for its own `entities`, so an Attribute a source
/// has of Halls is not one of an Entity asked for as a Room
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9882_a_linked_entity_gets_the_attributes_registered_for_its_own_type() -> Result<()> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let of = |relationship: &str, attribute: &str| q::attr(relationship).linked(attribute);
    for sensors in [Sensors::Here, Sensors::AtBoth] {
        let namespace = Namespace::fresh();
        let sensor_type = namespace.entity_type("Sensor")?;
        let having = |entity_type: &str, attribute: &str| -> Result<RegistrationInfo> {
            Ok(RegistrationInfo::builder()
                .entities([EntityInfo::new(namespace.entity_type(entity_type)?)])
                .property_names([attribute])
                .build()?)
        };
        let mut information = vec![having("Room", "temperature")?, having("Hall", "humidity")?];
        let here = [sensor(&namespace, 1, ("room", 1, "Room"))?, sensor(&namespace, 2, ("floor", 2, "Hall"))?];
        let mut at_b = places(&namespace)?;
        match sensors {
            Sensors::Here => {}
            Sensors::AtBoth => {
                information.push(RegistrationInfo::builder().entities([EntityInfo::new(sensor_type.clone())]).build()?);
                at_b.push(sensor(&namespace, 9, ("room", 1, "Room"))?);
            }
        }
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information(information)
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
        broker.entities().batch_create(&here).send().await?.done()?;
        broker_b.entities().batch_create(&at_b).send().await?.done()?;
        let filters = [
            (of("room", "humidity").gt(50).or(of("floor", "humidity").gt(50)), vec![2]),
            (of("room", "temperature").lt(30).or(of("floor", "humidity").gt(50)), vec![1, 2]),
            (of("room", "temperature").lt(30).or(of("floor", "temperature").lt(30)), vec![1]),
            (of("room", "humidity").gt(50), vec![]),
        ];
        for (index, (q, mut selected)) in filters.into_iter().enumerate() {
            if sensors == Sensors::AtBoth && selected.contains(&1) {
                selected.push(9);
            }
            let expected = selected.iter().map(|n| Ok(namespace.urn("Sensor", n)?)).collect::<Result<Vec<_>>>()?;
            let page = broker
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .entities()
                .query()
                .entity_type(&sensor_type)
                .q(q)
                .join(Join::Inline)
                .split_entities(EntitySplitting::Split)
                .count(ResultsCount::Include)
                .send()
                .await?;
            let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
            expect_that!(page.total(), some(eq(u64::try_from(expected.len())?)), "filter {index} {sensors:?}");
            expect_that!(answered, container_eq(expected), "filter {index} {sensors:?}");
        }
    }
    Ok(())
}
