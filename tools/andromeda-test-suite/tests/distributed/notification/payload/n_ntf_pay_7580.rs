//! A change its source matched under a `q` that follows a Relationship is relayed whatever this broker holds.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    subscribed_peer::register_subscribed_peer,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType},
    query::q,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: A Subscription on broker A by type with q room{temperature}>30, over an inclusive registration of broker B,
/// which holds a Room of 35 and a Room of 25 that broker A holds neither of, notifies the subscriber of a Sensor created
/// on B in the warm Room and never of one created in the cool Room; a second Sensor of the warm Room is notified too
/// once broker A holds an Entity of its own under the Room's id with a temperature of 20
/// Clause: 5.8.6, 5.8.1.4, 4.9
#[gtest]
#[tokio::test]
async fn n_ntf_pay_7580_a_change_the_source_matched_through_a_relationship_is_relayed_whatever_this_broker_holds() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let sensor_type = namespace.entity_type("Sensor")?;
    let room_type = namespace.entity_type("Room")?;
    let warm_id = namespace.urn("Room", "warm")?;
    let cool_id = namespace.urn("Room", "cool")?;
    let subscription_id = namespace.subscription_id(1)?;
    let room = |id, temperature: i64| {
        Entity::builder()
            .id(id)
            .entity_type(room_type.clone())
            .property("temperature", temperature)
            .build()
    };
    let sensor = |id, room| {
        Entity::builder()
            .id(id)
            .entity_type(sensor_type.clone())
            .property("battery", 79)
            .relationship("room", room)
            .build()
    };
    for (id, temperature) in [(&warm_id, 35), (&cool_id, 25)] {
        broker_b.entities().create(&room(id.clone(), temperature)?).send().await?.done()?;
    }
    register_subscribed_peer(&broker, &namespace, "Sensor", None).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([sensor_type.as_str()])
        .q(q::attr("room").linked("temperature").gt(30))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;

    let in_cool_id = namespace.urn("Sensor", "in-cool")?;
    let in_warm_id = namespace.urn("Sensor", "in-warm")?;
    broker_b.entities().create(&sensor(in_cool_id.clone(), cool_id)?).send().await?.done()?;
    broker_b.entities().create(&sensor(in_warm_id.clone(), warm_id.clone())?).send().await?.done()?;
    let notifications = sink.wait_for_at_least_where(1, &[BodyPattern::Contains(in_warm_id.to_string())], 1).await?;
    expect_that!(notifications, len(eq(1)));
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.subscription_id(), eq(&subscription_id));
    expect_that!(notification.data().as_slice(), elements_are![has_id(&in_warm_id)]);

    broker.entities().create(&room(warm_id.clone(), 20)?).send().await?.done()?;
    let later_id = namespace.urn("Sensor", "later")?;
    broker_b.entities().create(&sensor(later_id.clone(), warm_id)?).send().await?.done()?;
    let later = sink.wait_for_at_least_where(1, &[BodyPattern::Contains(later_id.to_string())], 1).await?;
    expect_that!(later, len(eq(1)));
    expect_that!(sink.received_where(1, &[BodyPattern::Contains(in_cool_id.to_string())]).await?, is_empty());
    Ok(())
}
