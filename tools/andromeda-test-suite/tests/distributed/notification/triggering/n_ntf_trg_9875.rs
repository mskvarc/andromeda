//! A localOnly Subscription whose q follows a Relationship stays on its broker.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Relationship, VocabTerm},
    query::{Locality, q},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: with an inclusive registration of broker B for Rooms, a `localOnly` Subscription on broker A with a q asking for a
/// Room above 30 is notified of the Sensor created on A in a Room A holds at 35, and not of the one created before it in a
/// Room only B holds at 35
/// Clause: 5.8.6, 5.5.13, 4.9
/// Recorded: clause 5.5.13 has an operation limited to local scope executed "based on information available in the [...]
/// Context Broker directly targeted by the request"
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9875_a_local_only_subscription_does_not_follow_a_relationship_to_a_context_source() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let (sensor_type, room_type) = (namespace.entity_type("Sensor")?, namespace.entity_type("Room")?);
    for (n, holder) in [(1, &broker_b), (2, &broker)] {
        let room = Entity::builder()
            .id(namespace.urn("Room", n)?)
            .entity_type(room_type.clone())
            .property("temperature", 35)
            .build()?;
        holder.entities().create(&room).send().await?.done()?;
    }
    let (registration_id, subscription_id) = (namespace.registration_id(1)?, namespace.subscription_id(1)?);
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::RetrieveEntity, DistributedOperation::QueryEntity])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([sensor_type.as_str()])
        .q(q::attr("room").linked("temperature").gt(30).build()?)
        .locality(Locality::Local)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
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
    // The Sensors were created in turn, so a notification of the first would come before or beside that of the second.
    let notified = sink.wait_for_at_least(1, 1).await?;
    expect_that!(notified, len(eq(1)));
    let notification = notified.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), elements_are![has_id(&namespace.urn("Sensor", 2)?)]);
    Ok(())
}
