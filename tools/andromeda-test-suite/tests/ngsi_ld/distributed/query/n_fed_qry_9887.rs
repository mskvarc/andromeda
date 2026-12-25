//! A join of split Entities shows the parts there are, and takes one from a Context Source that offers no query.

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
use http::{Method, StatusCode};
use ngsi_ld::{
    http::headers::{Accept, NgsiLdWarnings},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over a Sensor stored here in a Room stored here with a temperature, one Context Source that offers Query Entities
/// alone answering 500 for the Room and one that offers Retrieve Entity alone answering with its humidity, Query Entities
/// with join inline and `splitEntities` true answers the Sensor with the Room in the two parts there are, beside one
/// `NGSILD-Warning`. A q over the Room does not have the first asked again nor the warning written twice. The second is
/// asked for the Room by Retrieve Entity, once for each answer
/// Clause: 4.3.6.7, 4.5.23, 4.20, 5.7.2.4, 6.3.17
#[gtest]
#[tokio::test]
async fn n_fed_qry_9887_a_join_shows_the_parts_there_are_beside_one_warning() -> Result<()> {
    for filtered in [false, true] {
        let namespace = Namespace::fresh();
        let broker = broker::front()?;
        let (failing, retrieving) = (ContextSource::start().await?, ContextSource::start().await?);
        let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
        let room_id = namespace.urn("Room", 1)?;
        let (failing_id, retrieving_id) = (namespace.registration_id("failing")?, namespace.registration_id("retrieving")?);
        for (id, source, operation) in [
            (&failing_id, &failing, DistributedOperation::QueryEntity),
            (&retrieving_id, &retrieving, DistributedOperation::RetrieveEntity),
        ] {
            let registration = CSourceRegistration::builder(source.root_endpoint()?)
                .id(id.clone())
                .information([RegistrationInfo::builder()
                    .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
                    .build()?])
                .mode(RegistrationMode::Inclusive)
                .operations([operation])
                .build()?;
            broker.registrations().register(&registration).send().await?;
        }
        let _cleanup = Cleanup::of(&broker).registration(&failing_id).registration(&retrieving_id);
        let retrieved = format!("/ngsi-ld/v1/entities/{room_id}");
        failing
            .answer(Method::GET, "/ngsi-ld/v1/entities", source_answer::status(StatusCode::INTERNAL_SERVER_ERROR))
            .await?;
        let humid = Entity::output_builder()
            .id(room_id.clone())
            .entity_type(room_type.clone())
            .property("humidity", 60)
            .build()?;
        retrieving.answer(Method::GET, &retrieved, source_answer::entity(&humid)).await?;
        let here = [
            Entity::builder()
                .id(room_id.clone())
                .entity_type(room_type.clone())
                .property("temperature", 20)
                .build()?,
            Entity::builder()
                .id(namespace.urn("Sensor", 1)?)
                .entity_type(sensor_type.clone())
                .relationship("room", Relationship::builder(room_id.clone()).object_type(VocabTerm::from(&room_type)))
                .build()?,
        ];
        broker.entities().batch_create(&here).send().await?.done()?;

        let page = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(&sensor_type)
            .maybe_q(filtered.then(|| q::attr("room").linked("temperature").lt(30)))
            .join(Join::Inline)
            .split_entities(EntitySplitting::Split)
            .send()
            .await?;
        let warnings = page.warnings().valid().map_or_default(NgsiLdWarnings::as_slice);
        expect_that!(warnings, len(eq(1)), "filtered {filtered}");
        let rooms = linked_entities(page.items().first().or_fail()?, &["room"]);
        expect_that!(rooms, len(eq(1)), "filtered {filtered}");
        expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(20))), "filtered {filtered}");
        expect_that!(rooms, each(has_attribute("humidity", any_attribute().value(60))), "filtered {filtered}");
        for source in [&failing, &retrieving] {
            expect_that!(source.received().await?, len(eq(1)), "filtered {filtered}");
        }
        expect_that!(retrieving.received_on(Method::GET, &retrieved).await?, len(eq(1)), "filtered {filtered}");
    }
    Ok(())
}
