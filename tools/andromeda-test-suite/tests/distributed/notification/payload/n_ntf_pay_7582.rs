//! The deletion of an entity its source matched is relayed under a `q` and a registration that names Attributes.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::lacks_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    subscribed_peer::register_subscribed_peer,
    system_time::{self, SystemMember},
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType},
    query::q,
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// Pins: A Subscription on broker A by type with `notificationTrigger` `entityDeleted` and q speed>10, over an inclusive
/// registration of broker B that names the Property speed, notifies the subscriber of the deletion on B of a Vehicle
/// with speed 20 as the Vehicle with its `deletedAt` and no attribute, as it does for a Vehicle deleted on A
/// Clause: 5.8.6, 5.8.1.4, 4.3.6.1
#[gtest]
#[tokio::test]
async fn n_ntf_pay_7582_the_deletion_of_an_entity_its_source_matched_is_relayed() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let held_here_id = namespace.urn("Vehicle", "a")?;
    let held_there_id = namespace.urn("Vehicle", "b")?;
    let subscription_id = namespace.subscription_id(1)?;
    for (client, id) in [(&broker, &held_here_id), (&broker_b, &held_there_id)] {
        let vehicle = Entity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 20)
            .build()?;
        client.entities().create(&vehicle).send().await?.done()?;
    }
    register_subscribed_peer(&broker, &namespace, "Vehicle", Some("speed")).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification_triggers([NotificationTrigger::EntityDeleted])
        .q(q::attr("speed").gt(10))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;

    for (client, id, arrivals) in [(&broker, &held_here_id, 1), (&broker_b, &held_there_id, 2)] {
        client.entities().delete(id).send().await?.done()?;
        let notification = sink.wait_for(1, arrivals).await?.entities(Lossless::Normalized)?;
        expect_that!(notification.data().as_slice(), elements_are![all!(has_id(id), lacks_attribute("speed"))]);
        let deleted = notification.data().first().or_fail()?;
        expect_that!(system_time::of_entity(deleted, SystemMember::DeletedAt).ok(), some(anything()));
    }
    Ok(())
}
