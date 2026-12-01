//! A subscription whose geoQ moved is notified at its new place.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, notification_sink::NotificationSink, nth::nth, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Entity,
        Lossless,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: a Subscription on the test's type with `geoQ` near;maxDistance==200 around (13.4, 52.52), updated to the
/// same relation around (13.41, 52.52), 677 m east, is notified of a Vehicle created at (13.41, 52.52)
/// Clause: 4.10, 5.8.2, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9049_a_subscription_whose_geo_q_moved_is_notified_at_its_new_place() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .geo_q(geoquery::near_max(200, Shape::Point(Position::try_new(13.4, 52.52)?)).build()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let fragment = SubscriptionFragment::builder()
        .geo_q(geoquery::near_max(200, Shape::Point(Position::try_new(13.41, 52.52)?)).build()?)
        .build()?;
    broker.subscriptions().update(&subscription_id, &fragment).send().await?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .geo_property("location", Shape::Point(Position::try_new(13.41, 52.52)?))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let notifications = sink.wait_for_at_least(1, 1).await?;
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), nth(0, has_id(&vehicle_id)));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
