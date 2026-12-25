//! A q over a Relationship reads a linked Entity from a Context Source that offers its retrieval alone, as the join does.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::has_attribute,
    linked_entity::linked_entities,
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::{headers::Accept, operation::ResultsCount},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over two Sensors stored here, each in a Room that a Context Source offering Retrieve Entity alone holds, one with
/// a humidity of 60 and one of 40, Query Entities with a q asking for a Room with a humidity above 50 and join inline
/// answers and counts the first Sensor with its Room, with `splitEntities` true and false. The source gets one retrieval
/// of each Room for the q, and with `splitEntities` false one more of the Room the join shows
/// Clause: 4.5.23.1, 4.3.6.7, 4.20, 5.7.2.4, 6.3.13
/// Recorded: no clause names the operation a linked Entity is read by, so one source is read for the q and for the join
#[gtest]
#[tokio::test]
async fn n_fed_qry_9891_a_filter_reads_a_linked_entity_from_a_source_that_offers_no_query() -> Result<()> {
    for (splitting, retrieved) in [(EntitySplitting::Split, &[1, 2][..]), (EntitySplitting::Whole, &[1, 1, 2])] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let source = ContextSource::start().await?;
        let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::RetrieveEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);
        let room_path = |n: u8| -> Result<String> { Ok(format!("/ngsi-ld/v1/entities/{}", namespace.urn("Room", n)?)) };
        let mut sensors = Vec::new();
        for (n, humidity) in [(1, 60), (2, 40)] {
            let room_id = namespace.urn("Room", n)?;
            let room = Entity::output_builder()
                .id(room_id.clone())
                .entity_type(room_type.clone())
                .property("humidity", humidity)
                .build()?;
            source.answer(Method::GET, &room_path(n)?, source_answer::entity(&room)).await?;
            sensors.push(
                Entity::builder()
                    .id(namespace.urn("Sensor", n)?)
                    .entity_type(sensor_type.clone())
                    .relationship("room", Relationship::builder(room_id).object_type(VocabTerm::from(&room_type)))
                    .build()?,
            );
        }
        broker.entities().batch_create(&sensors).send().await?.done()?;

        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&sensor_type)
            .q(q::attr("room").linked("humidity").gt(50))
            .join(Join::Inline)
            .split_entities(splitting)
            .count(ResultsCount::Include)
            .send()
            .await?;
        expect_that!(page.total(), some(eq(1)), "{splitting:?}");
        let answered: Vec<_> = page.items().iter().map(|sensor| sensor.id.clone()).collect();
        expect_that!(answered, elements_are![eq(&namespace.urn("Sensor", 1)?)], "{splitting:?}");
        let rooms = linked_entities(page.items().first().or_fail()?, &["room"]);
        expect_that!(rooms, len(eq(1)), "{splitting:?}");
        expect_that!(rooms, each(has_attribute("humidity", any_attribute().value(60))), "{splitting:?}");
        let mut asked: Vec<String> = source.received().await?.iter().map(|request| request.url.path().to_owned()).collect();
        asked.sort_unstable();
        let expected = retrieved.iter().map(|n| room_path(*n)).collect::<Result<Vec<_>>>()?;
        expect_that!(asked, eq(&expected), "{splitting:?}");
    }
    Ok(())
}
