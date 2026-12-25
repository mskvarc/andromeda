//! The join of a localOnly Subscription asks no Context Source for a linked Entity.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    linked_entity::{linked_entities, relationship_objects},
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    source_answer,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    model::{Entity, Input, Lossless, NgsiLdMediaType, Relationship, VocabTerm},
    query::{Join, Locality},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: over a Room that a Context Source registered for it alone holds, the creation of a Sensor in it notifies two
/// Subscriptions with join inline that differ in `localOnly` alone. The one with `localOnly` true is sent the Sensor with
/// the `object` of its Relationship and no Room, the other the Sensor with the Room, and the source gets one request. A
/// Subscription with a `timeInterval` is sent the same two notifications, and the source gets no request while the one
/// with `localOnly` true is notified twice, and one for each notification of the other
/// Clause: 5.5.13, 5.2.12, 4.5.23, 5.8.6
/// Recorded: Table 5.2.12-1 has "the execution of the request [...] limited to local scope (see clause 5.5.13)" where
/// `localOnly` is true
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9904_the_join_of_a_local_only_subscription_asks_no_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let source = ContextSource::start().await?;
    let sink = NotificationSink::start().await?;
    let (sensor_type, room_type, room_id) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?, namespace.urn("Room", 1)?);
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id(room_id.clone())])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let mut cleanup = Cleanup::of(&broker).registration(&registration_id);
    let room = Entity::output_builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    source
        .answer(Method::GET, &format!("/ngsi-ld/v1/entities/{room_id}"), source_answer::entity(&room))
        .await?;
    let subscription = |n: u32, locality: Locality, time_interval: Option<u32>| -> Result<Subscription<Input>> {
        let endpoint = Endpoint::builder(sink.endpoint(n)?).accept(NgsiLdMediaType::Json).build()?;
        Ok(Subscription::builder()
            .id(namespace.subscription_id(n)?)
            .entities([sensor_type.as_str()])
            .maybe_time_interval(time_interval)
            .locality(locality)
            .notification(NotificationParams::builder(endpoint).join(Join::Inline).build()?)
            .build()?)
    };

    let on_a_change = [(1, Locality::Local, 0), (2, Locality::Distributed, 1)];
    for (n, locality, _) in on_a_change {
        let subscription = subscription(n, locality, None)?;
        broker.subscriptions().create(&subscription).send().await?;
        cleanup = cleanup.subscription_of(&subscription);
    }
    let sensor = Entity::builder()
        .id(namespace.urn("Sensor", 1)?)
        .entity_type(sensor_type.clone())
        .relationship("room", Relationship::builder(room_id.clone()).object_type(VocabTerm::from(&room_type)))
        .build()?;
    broker.entities().create(&sensor).send().await?.done()?;
    for (n, _, rooms) in on_a_change {
        let notified = sink.wait_for(n, 1).await?.entities(Lossless::Normalized)?;
        let sensor = notified.data().first().or_fail()?;
        expect_that!(relationship_objects(sensor, "room"), elements_are![eq(&room_id)], "Subscription {n}");
        expect_that!(linked_entities(sensor, &["room"]), len(eq(rooms)), "Subscription {n}");
    }
    expect_that!(source.received().await?, len(eq(1)));

    // The one that asks is created last, so none of its requests are counted for the other.
    for (n, locality, rooms) in [(3, Locality::Local, 0), (4, Locality::Distributed, 1)] {
        let subscription = subscription(n, locality, Some(1))?;
        broker.subscriptions().create(&subscription).send().await?;
        cleanup = cleanup.subscription_of(&subscription);
        // The second notification comes after a whole evaluation of the Subscription.
        for received in sink.wait_for_at_least(n, 2).await? {
            let notified = received.entities(Lossless::Normalized)?;
            let sensor = notified.data().first().or_fail()?;
            expect_that!(relationship_objects(sensor, "room"), elements_are![eq(&room_id)], "Subscription {n}");
            expect_that!(linked_entities(sensor, &["room"]), len(eq(rooms)), "Subscription {n}");
        }
        expect_that!(source.received().await?, len(ge(1 + 2 * rooms)), "Subscription {n}");
        if locality == Locality::Local {
            expect_that!(source.received().await?, len(eq(1)), "Subscription {n}");
        }
    }
    Ok(())
}
