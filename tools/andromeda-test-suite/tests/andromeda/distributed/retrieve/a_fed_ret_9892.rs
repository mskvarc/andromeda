//! Retrieve Entity assembles the linked Entity of a join where the deployment takes Entities to be split.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    entity_matcher::{has_attribute, lacks_attribute},
    linked_entity::linked_entities,
    namespace::Namespace,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    http::{headers::Accept, operation::InlineJoin},
    model::{Entity, NgsiLdMediaType, Relationship, VocabTerm},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
};

/// Where the source is asked for its Entities.
const ENTITIES: &str = "/ngsi-ld/v1/entities";

/// Pins: over a Sensor in a Room, both stored here, the Room with a temperature, and a Context Source with the humidity of
/// the Room, Retrieve Entity of the Sensor with join inline shows the Room with both Attributes and asks the source once,
/// on the broker with `federation.query.split_entities` set to `split`, and with the temperature alone, asking the source
/// for nothing, on the one that keeps its default
/// Clause: 4.3.6.7, 4.5.23, 5.7.1.4
/// Recorded: clause 5.7.1.4 gives a retrieval no `splitEntities`, so the default of the deployment decides how the linked
/// Entities of its join are held
#[gtest]
#[tokio::test]
async fn a_fed_ret_9892_a_retrieval_joins_split_entities_where_the_deployment_says_they_are() -> Result<()> {
    for (role, requests) in [(BrokerRole::NotRecorded, 1), (BrokerRole::Front, 0)] {
        let namespace = Namespace::fresh();
        let broker = broker::client(role)?;
        let source = ContextSource::start().await?;
        let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
        let (sensor_id, room_id) = (namespace.urn("Sensor", 1)?, namespace.urn("Room", 1)?);
        let registration_id = namespace.registration_id(1)?;
        let registration = CSourceRegistration::builder(source.root_endpoint()?)
            .id(registration_id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations([DistributedOperation::QueryEntity])
            .build()?;
        broker.registrations().register(&registration).send().await?;
        let _cleanup = Cleanup::of(&broker).registration(&registration_id);
        let humid = Entity::output_builder()
            .id(room_id.clone())
            .entity_type(room_type.clone())
            .property("humidity", 60)
            .build()?;
        source.answer(Method::GET, ENTITIES, source_answer::entities(&[humid])).await?;
        let here = [
            Entity::builder()
                .id(room_id.clone())
                .entity_type(room_type.clone())
                .property("temperature", 20)
                .build()?,
            Entity::builder()
                .id(sensor_id.clone())
                .entity_type(sensor_type)
                .relationship("room", Relationship::builder(room_id).object_type(VocabTerm::from(&room_type)))
                .build()?,
        ];
        broker.entities().batch_create(&here).send().await?.done()?;

        let retrieved = broker
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&sensor_id)
            .join(InlineJoin::Inline)
            .send()
            .await?;
        let rooms = linked_entities(retrieved.body(), &["room"]);
        expect_that!(rooms, len(eq(1)), "{role:?}");
        expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(20))), "{role:?}");
        if requests == 0 {
            expect_that!(rooms, each(lacks_attribute("humidity")), "{role:?}");
        } else {
            expect_that!(rooms, each(has_attribute("humidity", any_attribute().value(60))), "{role:?}");
        }
        expect_that!(source.received().await?, len(eq(requests)), "{role:?}");
    }
    Ok(())
}
