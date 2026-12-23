//! The selectors of the subscription decide a relayed entity whose filters its source decided.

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
    query::{EntitySelector, builders::SelectorTypeBuilder, q},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: A Subscription on broker A by type and an `idPattern` that ends in -1, with q room{temperature}>30, over an
/// inclusive registration of broker B that names an `idPattern` of its own, notifies the subscriber of the Sensor
/// ending in -1 created on B in a Room of 35 held there, and never of the Sensor ending in -3 created in that Room
/// before it
/// Clause: 5.8.6, 5.8.1.4, 5.12
/// Recorded: the copy carries the registered `idPattern` alone, since clause 5.12 takes two patterns as matching, so
/// broker B notifies both Sensors and broker A keeps the one its Subscription selects
#[gtest]
#[tokio::test]
async fn n_ntf_pay_7581_the_id_pattern_of_the_subscription_decides_what_a_source_matched() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let sensor_type = namespace.entity_type("Sensor")?;
    let room_id = namespace.urn("Room", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let room = Entity::builder()
        .id(room_id.clone())
        .entity_type(namespace.entity_type("Room")?)
        .property("temperature", 35)
        .build()?;
    broker_b.entities().create(&room).send().await?.done()?;
    register_subscribed_peer(&broker, &namespace, "Sensor", None).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&subscription_id);
    let selector = EntitySelector::new(SelectorTypeBuilder::from(&sensor_type).build()?).with_id_pattern(namespace.id_pattern_ending("Sensor", "1$")?);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([selector])
        .q(q::attr("room").linked("temperature").gt(30))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;

    let unselected_id = namespace.urn("Sensor", 3)?;
    let selected_id = namespace.urn("Sensor", 1)?;
    for id in [&unselected_id, &selected_id] {
        let sensor = Entity::builder()
            .id(id.clone())
            .entity_type(sensor_type.clone())
            .property("battery", 79)
            .relationship("room", room_id.clone())
            .build()?;
        broker_b.entities().create(&sensor).send().await?.done()?;
    }
    let notifications = sink.wait_for_at_least(1, 1).await?;
    expect_that!(notifications, len(eq(1)));
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), elements_are![has_id(&selected_id)]);
    expect_that!(sink.received_where(1, &[BodyPattern::Contains(unselected_id.to_string())]).await?, is_empty());
    Ok(())
}
