//! A join shows a linked Entity in all its parts where Entities are split.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    linked_entity::linked_entities,
    namespace::Namespace,
    outcome::Done,
    peer_role::PeerRole,
    received_status::ExpectedStatus,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{
        headers::Accept,
        operation::{EntityMapRequest, QueryMethod},
    },
    model::{Entity, Input, NgsiLdMediaType, Output, Property, Relationship, VocabTerm},
    query::{EntitySplitting, Join, Locality, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// What each broker holds.
struct Parts {
    /// The front broker's Entities.
    here: Vec<Entity<Input>>,
    /// Broker B's.
    at_b: Vec<Entity<Input>>,
}

/// Sensor 1 here in Room 1, which has a temperature here and a humidity at broker B, the newer reading of its pressure
/// and one that has expired. Its Floor is named by the part at B alone, and has a name here and a level there.
fn parts(namespace: &Namespace) -> Result<Parts> {
    let entity = |kind: &str| -> Result<_> { Ok(Entity::builder().id(namespace.urn(kind, 1)?).entity_type(namespace.entity_type(kind)?)) };
    let link = |kind: &str| -> Result<_> { Ok(Relationship::builder(namespace.urn(kind, 1)?).object_type(VocabTerm::from(&namespace.entity_type(kind)?))) };
    let pressure = |value: i64, observed_at: &str| -> Result<_> { Ok(Property::builder(value).observed_at(observed_at.parse()?)) };
    let expired = Property::builder(1).expires_at("2020-01-01T00:00:00Z".parse()?);
    let here = vec![
        entity("Sensor")?.relationship("room", link("Room")?).build()?,
        entity("Room")?
            .property("temperature", 20)
            .property("pressure", pressure(990, "2026-11-06T09:00:00Z")?)
            .build()?,
        entity("Floor")?.property("name", "ground").build()?,
    ];
    let at_b = vec![
        entity("Room")?
            .property("humidity", 60)
            .property("pressure", pressure(1010, "2026-11-06T10:00:00Z")?)
            .property("smoke", expired)
            .relationship("floor", link("Floor")?)
            .build()?,
        entity("Floor")?.property("level", 9).build()?,
    ];
    Ok(Parts { here, at_b })
}

/// Whether an inline join nested the Room under `sensor`, and the Floor under the Room, each with the Attributes of both its
/// parts.
fn shows_all_parts(sensor: &Entity<Output>) -> Result<()> {
    let rooms = linked_entities(sensor, &["room"]);
    verify_that!(rooms, len(eq(1)))?;
    for (name, value) in [("temperature", 20), ("humidity", 60), ("pressure", 1010)] {
        verify_that!(rooms, each(has_attribute(name, any_attribute().value(value))))?;
    }
    verify_that!(rooms, each(lacks_attribute("smoke")))?;
    let floors = linked_entities(sensor, &["room", "floor"]);
    verify_that!(floors, len(eq(1)))?;
    verify_that!(floors, each(has_attribute("name", any_attribute().value("ground"))))?;
    verify_that!(floors, each(has_attribute("level", any_attribute().value(9))))
}

/// Pins: over a Sensor stored here, in a Room and on its Floor held in a part here and one at broker B, Query Entities
/// with join and `joinLevel` 2, by GET and by POST, with and without a q over the Room, and for a page under its
/// `EntityMap`, shows with `splitEntities` true the Room with the Attributes of both parts and the newer pressure of
/// the two, and the Floor that only the part at B names with those of both of its own, each once. An Attribute of B
/// that has expired is not shown. With `splitEntities` false, and with `local` true, the Room has the Attributes stored
/// here and names no Floor
/// Clause: 4.3.6.7, 4.5.23, 4.5.23.2, 4.5.23.3, 4.5.5.3, 5.2.23, 5.7.2.4, 6.23.3.1
#[gtest]
#[tokio::test]
async fn n_lnk_qry_9884_a_join_shows_all_parts_of_a_split_linked_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let sensor_type = namespace.entity_type("Sensor")?;
    let registration_id = namespace.registration_id(1)?;
    let registered = |kind: &str| -> Result<EntityInfo> { Ok(EntityInfo::new(namespace.entity_type(kind)?).with_id_pattern(namespace.id_pattern(kind)?)) };
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([registered("Sensor")?, registered("Room")?, registered("Floor")?])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let Parts { here, at_b } = parts(&namespace)?;
    broker.entities().batch_create(&here).send().await?.done()?;
    broker_b.entities().batch_create(&at_b).send().await?.done()?;

    let reading = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reading.entities();
    let query = |join| entities.query().entity_type(&sensor_type).join(join).join_level(2);
    let (sensor_id, room_id, floor_id) = (namespace.urn("Sensor", 1)?, namespace.urn("Room", 1)?, namespace.urn("Floor", 1)?);
    let warm = || q::attr("room").linked("temperature").lt(30);
    for (method, filter) in [(QueryMethod::Get, None), (QueryMethod::Get, Some(warm())), (QueryMethod::Post, Some(warm()))] {
        let way = format!("{method:?} q {}", filter.is_some());
        let split = |join| query(join).method(method).maybe_q(filter.clone()).split_entities(EntitySplitting::Split);
        let page = split(Join::Inline).send().await?;
        expect_that!(page.items(), len(eq(1)), "{way}");
        shows_all_parts(page.items().first().or_fail()?).with_failure_message(|| way.clone())?;

        let page = split(Join::Flat).send().await?;
        let answered: Vec<_> = page.items().iter().map(|entity| entity.id.clone()).collect();
        expect_that!(answered, container_eq([sensor_id.clone(), room_id.clone(), floor_id.clone()]), "{way}");
        let room = page.items().iter().find(|entity| entity.id == room_id).or_fail()?;
        expect_that!(room, has_attribute("temperature", any_attribute().value(20)), "{way}");
        expect_that!(room, has_attribute("humidity", any_attribute().value(60)), "{way}");
    }

    let created = broker
        .with_heads()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .query()
        .entity_type(&sensor_type)
        .join(Join::Inline)
        .join_level(2)
        .split_entities(EntitySplitting::Split)
        .entity_map(&EntityMapRequest::returned())
        .send()
        .await?
        .expecting(StatusCode::CREATED)?;
    let map = EntityMapRequest::reuse(created.entity_map().valid().or_fail()?.clone());
    let page = query(Join::Inline).split_entities(EntitySplitting::Split).entity_map(&map).send().await?;
    shows_all_parts(page.items().first().or_fail()?).with_failure_message(|| "under an EntityMap".to_owned())?;

    for page in [
        query(Join::Inline).split_entities(EntitySplitting::Whole).send().await?,
        query(Join::Inline)
            .split_entities(EntitySplitting::Split)
            .locality(Locality::Local)
            .send()
            .await?,
    ] {
        let rooms = linked_entities(page.items().first().or_fail()?, &["room"]);
        expect_that!(rooms, len(eq(1)));
        expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(20))));
        expect_that!(rooms, each(has_attribute("pressure", any_attribute().value(990))));
        expect_that!(rooms, each(lacks_attribute("humidity")));
        expect_that!(rooms, each(lacks_attribute("floor")));
    }
    Ok(())
}
