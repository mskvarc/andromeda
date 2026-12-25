//! A join shows a linked Entity of a Context Source that offers a query and no retrieval.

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
    http::{headers::Accept, operation::InlineJoin},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over a Sensor stored here, whose Room broker B holds and is registered for with `queryEntity` alone, Query
/// Entities with join inline nests the Room with `splitEntities` true and false, with a q the Room meets and without.
/// With `splitEntities` false and `joinLevel` 2 the Floor the Room names at B, which no registration is for, is nested
/// in the Room, and join flat answers Sensor, Room and Floor. Retrieve Entity of the Sensor nests both alike
/// Clause: 4.5.23.1, 4.5.23.2, 4.5.23.3, 5.7.1.5, 5.7.2.5
/// Recorded: clause 4.5.23.1 joins an Entity a Relationship with an `objectType` names and says of no operation that it is
/// read by it
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9920_a_join_shows_an_entity_of_a_source_that_offers_a_query_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let [sensor_type, room_type, floor_type] = [
        namespace.entity_type("Sensor")?,
        namespace.entity_type("Room")?,
        namespace.entity_type("Floor")?,
    ];
    let [sensor_id, room_id, floor_id] = [namespace.urn("Sensor", 1)?, namespace.urn("Room", 1)?, namespace.urn("Floor", 1)?];
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .relationship("floor", Relationship::builder(floor_id.clone()).object_type(VocabTerm::from(&floor_type)))
        .build()?;
    let floor = Entity::builder().id(floor_id.clone()).entity_type(floor_type).property("level", 3).build()?;
    broker_b.entities().batch_create(&[room, floor]).send().await?.done()?;
    let sensor = Entity::builder()
        .id(sensor_id.clone())
        .entity_type(sensor_type.clone())
        .relationship("room", Relationship::builder(room_id.clone()).object_type(VocabTerm::from(&room_type)))
        .build()?;
    broker.entities().create(&sensor).send().await?.done()?;

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    let query = |join, level: u32| entities.query().entity_type(&sensor_type).join(join).join_level(level);
    let warm = || q::attr("room").linked("temperature").gt(30);
    for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
        for filter in [None, Some(warm())] {
            let way = format!("{splitting:?} q {}", filter.is_some());
            let page = query(Join::Inline, 1).maybe_q(filter).split_entities(splitting).send().await?;
            let rooms = linked_entities(page.items().first().or_fail()?, &["room"]);
            expect_that!(rooms, len(eq(1)), "{way}");
            expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(35))), "{way}");
        }
    }

    let page = query(Join::Inline, 2).split_entities(EntitySplitting::Whole).send().await?;
    let floors = linked_entities(page.items().first().or_fail()?, &["room", "floor"]);
    expect_that!(floors, len(eq(1)));
    expect_that!(floors, each(has_attribute("level", any_attribute().value(3))));
    let page = query(Join::Flat, 2).split_entities(EntitySplitting::Whole).send().await?;
    let answered: Vec<_> = page.items().iter().map(|entity| entity.id.clone()).collect();
    expect_that!(answered, container_eq([sensor_id.clone(), room_id, floor_id]));

    let retrieved = entities.retrieve(&sensor_id).join(InlineJoin::Inline).join_level(2.try_into()?).send().await?;
    let rooms = linked_entities(retrieved.body(), &["room"]);
    expect_that!(rooms, len(eq(1)));
    expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(35))));
    expect_that!(linked_entities(retrieved.body(), &["room", "floor"]), len(eq(1)));
    Ok(())
}
