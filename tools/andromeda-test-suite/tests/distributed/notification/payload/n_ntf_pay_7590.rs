//! A holder that deletes its part of a split entity has not deleted the entity.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    subscribed_peer::register_subscribed_peer,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, NgsiLdMediaType},
    query::EntitySplitting,
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// Pins: A Subscription on broker A by type with `splitEntities` true and `notificationTrigger` `entityDeleted`, over
/// an inclusive registration of broker B, notifies nothing when B deletes its part of a Vehicle whose colour broker A
/// holds, and notifies the deletion of a Vehicle that B alone held
/// Clause: 5.8.6, 5.8.1.4, 4.3.6.1
/// Recorded: clause 5.8.6 notifies the Entity merged from its holders, which stands while one of them holds a part
#[gtest]
#[tokio::test]
async fn n_ntf_pay_7590_the_deletion_of_a_part_of_a_split_entity_is_no_deletion_of_the_entity() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let split_id = namespace.urn("Vehicle", "split")?;
    let whole_id = namespace.urn("Vehicle", "whole")?;
    let subscription_id = namespace.subscription_id(1)?;
    for (client, id, property) in [(&broker, &split_id, "colour"), (&broker_b, &split_id, "speed"), (&broker_b, &whole_id, "speed")] {
        let part = Entity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property(property, 40)
            .build()?;
        client.entities().create(&part).send().await?.done()?;
    }
    register_subscribed_peer(&broker, &namespace, "Vehicle", None).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .split_entities(EntitySplitting::Split)
        .notification_triggers([NotificationTrigger::EntityDeleted])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;

    for id in [&split_id, &whole_id] {
        broker_b.entities().delete(id).send().await?.done()?;
    }
    let notifications = sink.wait_for_at_least_where(1, &[BodyPattern::Contains(whole_id.to_string())], 1).await?;
    expect_that!(notifications, len(eq(1)));
    expect_that!(sink.received_where(1, &[BodyPattern::Contains(split_id.to_string())]).await?, is_empty());
    Ok(())
}
