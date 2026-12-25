//! An Entity the Attribute list leaves out of the answer declares nothing of the linked Entity it names.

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
    /// Broker B holds Sensor 9, which names Place 1 as a Room and has a serial.
    AtBoth,
}

/// Whether a Sensor has the Attribute the list names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Serial {
    /// It has.
    Held,
    /// It has not.
    Missing,
}

/// Sensor `n`, which declares Place 1 to be of `object_type`.
fn sensor(namespace: &Namespace, n: u8, object_type: &str, serial: Serial) -> Result<Entity<Input>> {
    let object_type = namespace.entity_type(object_type)?;
    let sensor = Entity::builder()
        .id(namespace.urn("Sensor", n)?)
        .entity_type(namespace.entity_type("Sensor")?)
        .relationship(
            "inPlace",
            Relationship::builder(namespace.urn("Place", 1)?).object_type(VocabTerm::from(&object_type)),
        );
    Ok(match serial {
        Serial::Held => sensor.property("serial", n).build()?,
        Serial::Missing => sensor.build()?,
    })
}

/// Pins: over one registration of broker B for the temperature of Rooms and the humidity of Halls, and one Place B holds
/// as both, which Sensor 1 names as a Hall and Sensor 2, the one of them with a serial, as a Room, Query Entities with
/// `splitEntities` true and a q that asks for a humidity of the Place answers and counts both Sensors, and neither where
/// `attrs` names the serial: Sensor 1 is in no answer then, and nobody else declares the Place a Hall. So whether every
/// Sensor is stored here or broker B holds one
/// Clause: 4.3.6.7, 4.5.23.1, 5.12, 5.7.2.4, 6.3.13
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9890_an_entity_the_attribute_list_leaves_out_says_nothing_of_a_linked_one() -> Result<()> {
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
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
        let place = Entity::builder()
            .id(namespace.urn("Place", 1)?)
            .entity_type(vec![namespace.entity_type("Room")?, namespace.entity_type("Hall")?])
            .property("temperature", 20)
            .property("humidity", 60)
            .build()?;
        let mut at_b = vec![place];
        let mut every_sensor = vec![1, 2];
        match sensors {
            Sensors::Here => {}
            Sensors::AtBoth => {
                information.push(RegistrationInfo::builder().entities([EntityInfo::new(sensor_type.clone())]).build()?);
                at_b.push(sensor(&namespace, 9, "Room", Serial::Held)?);
                every_sensor.push(9);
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
        let here = [sensor(&namespace, 1, "Hall", Serial::Missing)?, sensor(&namespace, 2, "Room", Serial::Held)?];
        broker.entities().batch_create(&here).send().await?.done()?;
        broker_b.entities().batch_create(&at_b).send().await?.done()?;
        for (listed, selected) in [(None, every_sensor), (Some("serial"), Vec::new())] {
            let expected = selected.iter().map(|n| Ok(namespace.urn("Sensor", *n)?)).collect::<Result<Vec<_>>>()?;
            let page = broker
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .entities()
                .query()
                .entity_type(&sensor_type)
                .attrs(listed)
                .q(q::attr("inPlace").linked("humidity").gt(50))
                .join(Join::Inline)
                .split_entities(EntitySplitting::Split)
                .count(ResultsCount::Include)
                .send()
                .await?;
            let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
            expect_that!(page.total(), some(eq(u64::try_from(expected.len())?)), "attrs {listed:?} {sensors:?}");
            expect_that!(answered, container_eq(expected), "attrs {listed:?} {sensors:?}");
        }
    }
    Ok(())
}
