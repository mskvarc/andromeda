//! A Subscription whose q follows a Relationship asks no Context Source for the Entity it names.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Relationship, VocabTerm},
    query::q,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: with an inclusive registration of a Context Source for Rooms, a Subscription with a `timeInterval` and a q asking
/// for a Room above 30 notifies of the Sensor in a Room of 35 stored on the broker and not of the one whose Room is not
/// stored there, and the Context Source is asked nothing
/// Clause: 5.8.6, 4.9, 4.5.23.1
/// Recorded: a Subscription follows a Relationship only to Entities stored on its broker, so a source that is slow to
/// answer delays no notification
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9874_a_periodic_subscription_asks_no_context_source_for_a_linked_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let sink = NotificationSink::start().await?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    let (registration_id, subscription_id) = (namespace.registration_id(1)?, namespace.subscription_id(1)?);
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id).subscription(&subscription_id);
    let stored = Entity::builder()
        .id(namespace.urn("Room", 2)?)
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    broker.entities().create(&stored).send().await?.done()?;
    for n in [1, 2] {
        let sensor = Entity::builder()
            .id(namespace.urn("Sensor", n)?)
            .entity_type(sensor_type.clone())
            .relationship(
                "room",
                Relationship::builder(namespace.urn("Room", n)?).object_type(VocabTerm::from(&room_type)),
            )
            .build()?;
        broker.entities().create(&sensor).send().await?.done()?;
    }
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([sensor_type.as_str()])
        .q(q::attr("room").linked("temperature").gt(30).build()?)
        .time_interval(1)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    // The second notification comes after a whole evaluation of the Subscription.
    for notified in sink.wait_for_at_least(1, 2).await? {
        let notification = notified.entities(Lossless::Normalized)?;
        expect_that!(notification.data().as_slice(), elements_are![has_id(&namespace.urn("Sensor", 2)?)]);
    }
    expect_that!(source.received().await?, is_empty());
    Ok(())
}
