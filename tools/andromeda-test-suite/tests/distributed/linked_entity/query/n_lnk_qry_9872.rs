//! A hop of q reaches a linked Entity that only a Context Source holds.

use andromeda_test_suite::{broker, broker::BrokerClient, broker_role::BrokerRole, cleanup::Cleanup, namespace::Namespace, outcome::Done, peer_role::PeerRole};
use googletest::prelude::*;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, EntityId, EntityTypeName, Input, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Whether the Relationship of a Sensor to its Room is annotated with the type of the Room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Annotation {
    /// It has an `objectType`.
    Typed,
    /// It has none.
    Untyped,
}

/// The Entities of one namespace: Sensor 1 and its warm Room 1 at broker B, Sensor 2 and its warm Room 2 at the front
/// broker, and at the front broker Sensor 3 in Room 1, Sensor 4 in Room 3, a cold one at broker B, and Sensor 5 naming a
/// Room by a URI too long to identify an Entity.
async fn place(broker: &BrokerClient, broker_b: &BrokerClient, namespace: &Namespace, annotation: Annotation) -> Result<EntityTypeName> {
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let room = |n: u8, temperature: i64| -> Result<Entity<Input>> {
        Ok(Entity::builder()
            .id(namespace.urn("Room", n)?)
            .entity_type(room_type.clone())
            .property("temperature", temperature)
            .build()?)
    };
    let sensor = |n: u8, room: EntityId| -> Result<Entity<Input>> {
        let object_type = match annotation {
            Annotation::Typed => Some(VocabTerm::from(&room_type)),
            Annotation::Untyped => None,
        };
        let relationship = Relationship::builder(room).maybe_object_type(object_type);
        Ok(Entity::builder()
            .id(namespace.urn("Sensor", n)?)
            .entity_type(sensor_type.clone())
            .relationship("room", relationship)
            .build()?)
    };
    broker_b
        .entities()
        .batch_create(&[room(1, 35)?, room(3, 20)?, sensor(1, namespace.urn("Room", 1)?)?])
        .send()
        .await?
        .done()?;
    broker
        .entities()
        .batch_create(&[
            room(2, 35)?,
            sensor(2, namespace.urn("Room", 2)?)?,
            sensor(3, namespace.urn("Room", 1)?)?,
            sensor(4, namespace.urn("Room", 3)?)?,
            sensor(5, namespace.urn("Room", "r".repeat(3000))?)?,
        ])
        .send()
        .await?
        .done()?;
    Ok(sensor_type)
}

/// Pins: over inclusive registrations of broker B for Sensors and Rooms, Query Entities with a q asking for a Room above 30
/// and join inline answers Sensor 1, held with its Room at B, Sensor 2, held with its Room here, and Sensor 3, held here
/// with its Room at B, and counts 3, with `splitEntities` true and false; Sensor 4, whose Room at B is cold, is in no
/// answer. Without an `objectType` on the Relationship Sensor 3 is in neither answer
/// Clause: 4.5.23.1, 4.9, 5.7.2.4, 6.3.13
/// Recorded: clause 4.5.23.1 has "Only Relationships targeting a locally stored Entity or Relationships annotated with an
/// `objectType` whose `object` is an Internal Linked Entity" be retrievable
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9872_a_hop_reaches_a_linked_entity_a_context_source_holds() -> Result<()> {
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    for annotation in [Annotation::Typed, Annotation::Untyped] {
        let namespace = Namespace::fresh();
        let registration_id = namespace.registration_id(1)?;
        let registered = |kind: &str| -> Result<EntityInfo> { Ok(EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)) };
        let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder().entities([registered("Sensor")?, registered("Room")?]).build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);
        let sensor_type = place(&broker, &broker_b, &namespace, annotation).await?;
        // Without an `objectType` broker B still follows the Relationship to the Room it holds, for a query it judges itself;
        // the front broker, which judges the merged Sensors under split entities, may not.
        let answers: [(EntitySplitting, &[u8]); 2] = match annotation {
            Annotation::Typed => [(EntitySplitting::Whole, &[1, 2, 3]), (EntitySplitting::Split, &[1, 2, 3])],
            Annotation::Untyped => [(EntitySplitting::Whole, &[1, 2]), (EntitySplitting::Split, &[2])],
        };
        for (splitting, expected) in answers {
            let page = broker
                .with_accept(Accept::new(NgsiLdMediaType::Json))
                .entities()
                .query()
                .entity_type(&sensor_type)
                .q(q::attr("room").linked("temperature").gt(30))
                .join(Join::Inline)
                .split_entities(splitting)
                .count(ResultsCount::Include)
                .send()
                .await?;
            let expected = expected.iter().map(|n| Ok(namespace.urn("Sensor", n)?)).collect::<Result<Vec<_>>>()?;
            let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
            expect_that!(answered, container_eq(expected.clone()), "{annotation:?} {splitting:?}");
            expect_that!(page.total(), some(eq(u64::try_from(expected.len())?)), "{annotation:?} {splitting:?}");
        }
    }
    Ok(())
}
