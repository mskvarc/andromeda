//! A notification nests an Entity only a Context Source holds under the Relationships that declare it.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    linked_entity::linked_entities,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Relationship, VocabTerm},
    query::{EntitySplitting, Join},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: over a Room broker B alone holds, a notification of the creation of a Sensor that names it in `near` without an
/// `objectType` and in `room` with one, to Subscriptions with join inline and `splitEntities` false and true, nests the
/// Room in `room` alone
/// Clause: 4.5.23.1, 4.5.23.2, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9923_a_notification_nests_an_entity_of_a_source_where_it_is_declared() -> Result<()> {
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
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // The registration is deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(room_type.clone())
        .property("temperature", 35)
        .build()?;
    broker_b.entities().create(&room).send().await?.done()?;
    let ways = [(1, EntitySplitting::Whole), (2, EntitySplitting::Split)];
    for (n, splitting) in ways {
        let subscription = Subscription::builder()
            .id(namespace.subscription_id(n)?)
            .entities([sensor_type.as_str()])
            .split_entities(splitting)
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
        .relationship("near", Relationship::builder(room_id.clone()))
        .relationship("room", Relationship::builder(room_id).object_type(VocabTerm::from(&room_type)))
        .build()?;
    broker.entities().create(&sensor).send().await?.done()?;
    for (n, splitting) in ways {
        let notifications = sink.wait_for_at_least(n, 1).await?;
        let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
        let notified = notification.data().first().or_fail()?;
        expect_that!(linked_entities(notified, &["near"]), is_empty(), "{splitting:?}");
        expect_that!(linked_entities(notified, &["room"]), len(eq(1)), "{splitting:?}");
    }
    Ok(())
}
