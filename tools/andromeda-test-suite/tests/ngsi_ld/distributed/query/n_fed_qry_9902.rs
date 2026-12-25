//! A join of a query limited to the local scope asks no Context Source for a linked Entity.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::absent,
    linked_entity::{linked_entities, relationship_objects},
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::{headers::Accept, operation::QueryMethod},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, Locality},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over Sensor 1 in Room 1, which a Context Source registered for it alone holds, and Sensor 2 in Room 2, which is
/// stored here, Query Entities of the Sensors with `local` true shows Room 2 alone, by GET and by POST, with join inline
/// and flat, and with `splitEntities` false and true. Sensor 1 keeps the `object` of its Relationship, no
/// `NGSILD-Warning` is written and the source gets no request. With `local` false the same query shows both Rooms and
/// the source gets one
/// Clause: 5.5.13, 6.3.18, 4.5.23, 4.5.23.1, 5.7.2.4
#[gtest]
#[tokio::test]
async fn n_fed_qry_9902_a_join_limited_to_the_local_scope_asks_no_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let rooms = [namespace.urn("Room", 1)?, namespace.urn("Room", 2)?];
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id(rooms[0].clone())])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let there = Entity::output_builder()
        .id(rooms[0].clone())
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    source
        .answer(Method::GET, &format!("/ngsi-ld/v1/entities/{}", rooms[0]), source_answer::entity(&there))
        .await?;
    let mut here = vec![
        Entity::builder()
            .id(rooms[1].clone())
            .entity_type(room_type.clone())
            .property("temperature", 20)
            .build()?,
    ];
    for (n, room) in (1..).zip(&rooms) {
        here.push(
            Entity::builder()
                .id(namespace.urn("Sensor", n)?)
                .entity_type(sensor_type.clone())
                .relationship("room", Relationship::builder(room.clone()).object_type(VocabTerm::from(&room_type)))
                .build()?,
        );
    }
    broker.entities().batch_create(&here).send().await?.done()?;

    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    for method in [QueryMethod::Get, QueryMethod::Post] {
        for join in [Join::Inline, Join::Flat] {
            for splitting in [EntitySplitting::Whole, EntitySplitting::Split] {
                for (locality, shown) in [(Locality::Local, &rooms[1..]), (Locality::Distributed, &rooms[..])] {
                    let case = format!("{method:?} {join:?} {splitting:?} {locality:?}");
                    let asked_before = source.received().await?.len();
                    let page = reader
                        .entities()
                        .query()
                        .method(method)
                        .entity_type(&sensor_type)
                        .join(join)
                        .split_entities(splitting)
                        .locality(locality)
                        .send()
                        .await?;
                    let sensors: Vec<_> = page.items().iter().filter(|entity| !rooms.contains(&entity.id)).collect();
                    let named: Vec<_> = sensors.iter().flat_map(|sensor| relationship_objects(sensor, "room")).cloned().collect();
                    expect_that!(named, unordered_elements_are![eq(&rooms[0]), eq(&rooms[1])], "{case}");
                    let nested = sensors
                        .iter()
                        .flat_map(|sensor| linked_entities(sensor, &["room"]))
                        .filter_map(|room| room.id.clone());
                    let appended = page.items().iter().map(|entity| entity.id.clone()).filter(|id| rooms.contains(id));
                    let mut joined: Vec<_> = nested.chain(appended).collect();
                    joined.sort_unstable_by(|left, right| left.as_str().cmp(right.as_str()));
                    expect_that!(joined, container_eq(shown.to_vec()), "{case}");
                    if locality == Locality::Local {
                        expect_that!(page.warnings(), absent(), "{case}");
                    }
                    expect_that!(source.received().await?.len() - asked_before, eq(shown.len() - 1), "{case}");
                }
            }
        }
    }
    Ok(())
}
