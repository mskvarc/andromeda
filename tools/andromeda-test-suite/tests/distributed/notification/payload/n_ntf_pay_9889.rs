//! A relayed Entity is notified with its linked Entity in all its parts where Entities are split.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    core_context::core_context,
    entity_matcher::has_attribute,
    linked_entity::linked_entities,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    problem::answered,
    relayed_copy::{notification_body, placed_copy_id, register_copy_source, relay},
    source_answer,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Entity, Lossless, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: a relayed Vehicle in a City that is held in a part here and one at a Context Source is notified under a
/// Subscription with join inline and `splitEntities` true with the City nested under its `locatedIn` with the Attributes
/// of both parts, and the source is asked for the City once
/// Clause: 4.3.6.7, 4.5.23, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9889_a_relayed_entity_is_joined_to_all_parts_of_a_split_linked_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let (vehicles, cities) = (ContextSource::start().await?, ContextSource::start().await?);
    let (vehicle_type, city_type, city_id) = (namespace.entity_type("Vehicle")?, namespace.entity_type("City")?, namespace.urn("City", 1)?);
    register_copy_source(&broker, &vehicles, &namespace, "s1").await?;
    let registration_id = namespace.registration_id("cities")?;
    let registration = CSourceRegistration::builder(cities.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(city_type.clone()).with_id_pattern(namespace.id_pattern("City")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id);
    let here = Entity::builder()
        .id(city_id.clone())
        .entity_type(city_type.clone())
        .property("name", "Paris")
        .build()?;
    broker.entities().create(&here).send().await?.done()?;
    let there = Entity::output_builder()
        .id(city_id.clone())
        .entity_type(city_type.clone())
        .property("mayor", "Anne")
        .build()?;
    cities.answer(Method::GET, "/ngsi-ld/v1/entities", source_answer::entities(&[there])).await?;
    let subscription = Subscription::builder()
        .id(namespace.subscription_id(1)?)
        .entities([vehicle_type.as_str()])
        .split_entities(EntitySplitting::Split)
        .notification(
            NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?)
                .join(Join::Inline)
                .build()?,
        )
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&vehicles, "s1", &vehicle_type).await?;
    let relayed = Entity::output_builder()
        .id(namespace.urn("Vehicle", "join")?)
        .entity_type(vehicle_type)
        .relationship("locatedIn", Relationship::builder(city_id).object_type(VocabTerm::from(&city_type)))
        .build()?;
    let body = notification_body(&namespace, &copy_id, vec![relayed], core_context()?)?;
    let answer = relay(&broker, &APPLICATION_LD_JSON, &body).await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let notifications = sink.wait_for_at_least(1, 1).await?;
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    let nested = linked_entities(notification.data().first().or_fail()?, &["locatedIn"]);
    expect_that!(nested, len(eq(1)));
    expect_that!(nested, each(has_attribute("name", any_attribute().value("Paris"))));
    expect_that!(nested, each(has_attribute("mayor", any_attribute().value("Anne"))));
    expect_that!(cities.received().await?, len(eq(1)));
    Ok(())
}
