//! A join of a retrieval limited to the local scope asks no Context Source for a linked Entity.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    header_matcher::absent,
    identity_matcher::has_id,
    linked_entity::{linked_entities, relationship_objects},
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::{headers::Accept, operation::InlineJoin},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    query::Locality,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Pins: over a Sensor whose `room` names Room 1, which a Context Source registered for it alone holds, and whose
/// `office` names Room 2, which is stored here, Retrieve Entity of the Sensor with `local` true shows Room 2 alone, with
/// join inline and flat. The `room` keeps its `object`, no `NGSILD-Warning` is written and the source gets no request.
/// With `local` false the same retrieval shows both Rooms and the source gets one
/// Clause: 5.5.13, 6.3.18, 4.5.23, 4.5.23.1, 5.7.1.4
#[gtest]
#[tokio::test]
async fn n_fed_ret_9903_a_join_limited_to_the_local_scope_asks_no_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let (sensor_id, there_id, here_id) = (namespace.urn("Sensor", 1)?, namespace.urn("Room", 1)?, namespace.urn("Room", 2)?);
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id(there_id.clone())])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let there = Entity::output_builder()
        .id(there_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    source
        .answer(Method::GET, &format!("/ngsi-ld/v1/entities/{there_id}"), source_answer::entity(&there))
        .await?;
    let declared = VocabTerm::from(&room_type);
    let stored = [
        Entity::builder()
            .id(here_id.clone())
            .entity_type(room_type)
            .property("temperature", 20)
            .build()?,
        Entity::builder()
            .id(sensor_id.clone())
            .entity_type(sensor_type)
            .relationship("room", Relationship::builder(there_id.clone()).object_type(declared.clone()))
            .relationship("office", Relationship::builder(here_id.clone()).object_type(declared))
            .build()?,
    ];
    broker.entities().batch_create(&stored).send().await?.done()?;

    let reader = broker.with_accept(Accept::new(NgsiLdMediaType::Json));
    let entities = reader.entities();
    for (locality, asked) in [(Locality::Local, 0), (Locality::Distributed, 1)] {
        let nested = entities.retrieve(&sensor_id).join(InlineJoin::Inline).locality(locality).send().await?;
        expect_that!(relationship_objects(nested.body(), "room"), elements_are![eq(&there_id)], "{locality:?}");
        expect_that!(linked_entities(nested.body(), &["room"]), len(eq(asked)), "{locality:?}");
        expect_that!(linked_entities(nested.body(), &["office"]), elements_are![has_id(&here_id)], "{locality:?}");
        expect_that!(source.received().await?, len(eq(asked)), "{locality:?}");

        let flat = entities.retrieve_flattened(&sensor_id).locality(locality).send().await?;
        let answered: Vec<_> = flat.body().iter().map(|entity| entity.id.clone()).collect();
        let mut expected = vec![sensor_id.clone(), here_id.clone()];
        expected.extend((asked > 0).then(|| there_id.clone()));
        expect_that!(answered, container_eq(expected), "{locality:?}");
        if locality == Locality::Local {
            expect_that!(nested.warnings(), absent());
            expect_that!(flat.warnings(), absent());
        }
        expect_that!(source.received().await?, len(eq(2 * asked)), "{locality:?}");
    }
    Ok(())
}
