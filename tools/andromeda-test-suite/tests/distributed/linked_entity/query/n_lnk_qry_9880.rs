//! A hop of q reads the newer instance of a linked Entity in parts, whichever broker holds it.

use andromeda_test_suite::{broker, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, Input, NgsiLdMediaType, Property, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// When the instance of each broker was observed.
const EARLIER: &str = "2026-11-06T09:00:00Z";
/// When the newer of the two was.
const LATER: &str = "2026-11-06T10:00:00Z";

/// Whether broker B answers a linking Entity too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sensors {
    /// The front broker holds every Sensor.
    Here,
    /// Broker B holds a further one, in each Room.
    AtBoth,
}

/// Pins: over Room 1, whose temperature is 35 here and 20 at broker B, observed later there, and Room 2, 35 at broker B
/// and 20 here, observed later here, Query Entities of the Sensors in them with `splitEntities` true answers none with a q
/// asking for a Room above 30 and all with one asking for a Room below 30, and counts them, whether every Sensor is stored
/// here or broker B holds some
/// Clause: 4.5.5.3, 4.3.6.7, 5.7.2.4
/// Recorded: of conflicting instances "the one with the most recent `observedAt`" is provided, so the older one decides
/// no filter on the aggregated Entity
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9880_a_hop_reads_the_newer_instance_of_a_linked_entity_in_parts() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for sensors in [Sensors::Here, Sensors::AtBoth] {
        let namespace = Namespace::fresh();
        let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
        let registration_id = namespace.registration_id(1)?;
        let registered = |kind: &str| -> Result<EntityInfo> { Ok(EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)) };
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([registered("Sensor")?, registered("Room")?]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
        // cooldown that opens there holds back a later test's registration naming the same endpoint.
        let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
        let room = |n: u8, temperature: i64, observed_at: &str| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(namespace.urn("Room", n)?)
                .entity_type(room_type.clone())
                .property("temperature", Property::builder(temperature).observed_at(observed_at.parse()?))
                .build()?)
        };
        let sensor = |n: u8, room: u8| -> Result<Entity<Input>> {
            Ok(Entity::builder()
                .id(namespace.urn("Sensor", n)?)
                .entity_type(sensor_type.clone())
                .relationship(
                    "room",
                    Relationship::builder(namespace.urn("Room", room)?).object_type(VocabTerm::from(&room_type)),
                )
                .build()?)
        };
        let here = [room(1, 35, EARLIER)?, room(2, 20, LATER)?, sensor(1, 1)?, sensor(2, 2)?];
        broker.entities().batch_create(&here).send().await?.done()?;
        let mut at_b = vec![room(1, 20, LATER)?, room(2, 35, EARLIER)?];
        let numbers: &[u8] = match sensors {
            Sensors::Here => &[1, 2],
            Sensors::AtBoth => {
                at_b.extend([sensor(3, 1)?, sensor(4, 2)?]);
                &[1, 2, 3, 4]
            }
        };
        broker_b.entities().batch_create(&at_b).send().await?.done()?;
        let temperature = || q::attr("room").linked("temperature");
        for (q, expected) in [(temperature().gt(30), &[][..]), (temperature().lt(30), numbers)] {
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
            let expected = expected.iter().map(|n| Ok(namespace.urn("Sensor", n)?)).collect::<Result<Vec<_>>>()?;
            let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
            expect_that!(page.total(), some(eq(u64::try_from(expected.len())?)), "{sensors:?}");
            expect_that!(answered, container_eq(expected), "{sensors:?}");
        }
    }
    Ok(())
}
