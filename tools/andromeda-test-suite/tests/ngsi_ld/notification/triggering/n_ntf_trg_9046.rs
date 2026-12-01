//! A disjoint subscription is notified of an Entity outside its area.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, notification_sink::NotificationSink, nth::nth, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Entity,
        Lossless,
        NgsiLdMediaType,
        geometry::{LinearRing, Polygon, Position, Shape},
    },
    query::geoquery,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: a Subscription on the test's type with `geoQ` disjoint from the square of half side 0.01 degrees around
/// (13.4, 52.52) is notified of a Vehicle created at (13.5, 52.52), outside the square
/// Clause: 4.10, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9046_a_disjoint_subscription_is_notified_of_a_vehicle_outside_its_area() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let square = Shape::Polygon(Polygon::try_new(vec![LinearRing::try_new(vec![
        Position::try_new(13.39, 52.51)?,
        Position::try_new(13.41, 52.51)?,
        Position::try_new(13.41, 52.53)?,
        Position::try_new(13.39, 52.53)?,
        Position::try_new(13.39, 52.51)?,
    ])?])?);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .geo_q(geoquery::disjoint(square).build()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .geo_property("location", Shape::Point(Position::try_new(13.5, 52.52)?))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let notifications = sink.wait_for_at_least(1, 1).await?;
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), nth(0, has_id(&vehicle_id)));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
