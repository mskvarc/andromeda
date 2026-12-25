//! A notification joins a linked Entity in all its parts where the Entities of its Subscription are split.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    linked_entity::linked_entities,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join, Locality},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: over a Room held in a part here and one at broker B, a notification of the creation of a Sensor in it, to
/// Subscriptions with join inline, nests the Room with the Attributes of both parts for one with `splitEntities` true, and
/// with those stored here alone for one with `splitEntities` false and one with `localOnly` true beside `splitEntities`
/// true. The Subscriptions are notified of the same change and differ in nothing else
/// Clause: 4.3.6.7, 4.5.23, Table 5.2.12-1, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9888_a_notification_joins_all_parts_of_a_split_linked_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let sink = NotificationSink::start().await?;
    let (sensor_type, room_type, room_id) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?, namespace.urn("Room", 1)?);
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
    let room = || Entity::builder().id(room_id.clone()).entity_type(room_type.clone());
    broker.entities().create(&room().property("temperature", 20).build()?).send().await?.done()?;
    broker_b.entities().create(&room().property("humidity", 60).build()?).send().await?.done()?;
    for (n, splitting, locality) in [
        (1, EntitySplitting::Split, Locality::Distributed),
        (2, EntitySplitting::Whole, Locality::Distributed),
        (3, EntitySplitting::Split, Locality::Local),
    ] {
        let subscription = Subscription::builder()
            .id(namespace.subscription_id(n)?)
            .entities([sensor_type.as_str()])
            .split_entities(splitting)
            .locality(locality)
            .notification(
                NotificationParams::builder(Endpoint::builder(sink.endpoint(n)?).accept(NgsiLdMediaType::Json).build()?)
                    .join(Join::Inline)
                    .build()?,
            )
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
    }
    let sensor = Entity::builder()
        .id(namespace.urn("Sensor", 1)?)
        .entity_type(sensor_type)
        .relationship("room", Relationship::builder(room_id.clone()).object_type(VocabTerm::from(&room_type)))
        .build()?;
    broker.entities().create(&sensor).send().await?.done()?;
    for (n, parts) in [(1, 2), (2, 1), (3, 1)] {
        let notifications = sink.wait_for_at_least(n, 1).await?;
        let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
        let rooms = linked_entities(notification.data().first().or_fail()?, &["room"]);
        expect_that!(rooms, len(eq(1)), "Subscription {n}");
        expect_that!(rooms, each(has_attribute("temperature", any_attribute().value(20))), "Subscription {n}");
        if parts == 2 {
            expect_that!(rooms, each(has_attribute("humidity", any_attribute().value(60))), "Subscription {n}");
        } else {
            expect_that!(rooms, each(lacks_attribute("humidity")), "Subscription {n}");
        }
    }
    Ok(())
}
