//! A join over more split Entities than one request gathers is answered.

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

/// The Sensors broker F stores. It gathers at most five Entities for one forwarded query.
const SENSORS: u32 = 4;

/// The Rooms each Sensor names, which no other names.
const ROOMS: u32 = 3;

/// Pins: over 4 Sensors broker F stores, each in 3 Rooms of its own that are in a part here and one at broker B, F gathering
/// at most 5 Entities for one forwarded query, Query Entities with join inline and `splitEntities` true answers every
/// Sensor with its Rooms in both parts
/// Clause: 4.5.23, 4.3.6.7, 5.7.2.4, 6.3.13
/// Recorded: a linked Entity that can't be resolved leaves its Relationship as it is, so the bound of a query refuses no
/// join
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9885_no_bound_on_what_a_query_gathers_refuses_a_join_of_split_entities() -> Result<()> {
    let namespace = Namespace::fresh();
    let (bounded, broker_b) = (broker::client(BrokerRole::F)?, broker::client(BrokerRole::B)?);
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    bounded.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&bounded).registration(&registration_id);
    let (mut here, mut at_b) = (Vec::new(), Vec::new());
    for n in 0..SENSORS * ROOMS {
        let room = || -> Result<_> { Ok(Entity::builder().id(namespace.urn("Room", n)?).entity_type(room_type.clone())) };
        here.push(room()?.property("temperature", n).build()?);
        at_b.push(room()?.property("humidity", n + 40).build()?);
    }
    let rooms_of = |sensor: u32| (0..ROOMS).map(move |room| sensor * ROOMS + room);
    for n in 0..SENSORS {
        let rooms = rooms_of(n).map(|room| Ok(namespace.urn("Room", room)?)).collect::<Result<Vec<_>>>()?;
        here.push(
            Entity::builder()
                .id(namespace.urn("Sensor", n)?)
                .entity_type(sensor_type.clone())
                .relationship("rooms", Relationship::builder(rooms).object_type(VocabTerm::from(&room_type)))
                .build()?,
        );
    }
    bounded.entities().batch_create(&here).send().await?.done()?;
    broker_b.entities().batch_create(&at_b).send().await?.done()?;
    let page = bounded
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&sensor_type)
        .join(Join::Inline)
        .split_entities(EntitySplitting::Split)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(usize::try_from(SENSORS)?)));
    for n in 0..SENSORS {
        let id = namespace.urn("Sensor", n)?;
        let sensor = page.items().iter().find(|sensor| sensor.id == id).or_fail()?;
        let rooms = linked_entities(sensor, &["rooms"]);
        expect_that!(rooms, len(eq(usize::try_from(ROOMS)?)), "Sensor {n}");
        for (room, number) in rooms.iter().zip(rooms_of(n)) {
            expect_that!(room, has_attribute("temperature", any_attribute().value(number)), "Room {number}");
            expect_that!(room, has_attribute("humidity", any_attribute().value(number + 40)), "Room {number}");
        }
    }
    Ok(())
}
