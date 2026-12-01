//! A near subscription is notified when an Entity enters its reach.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    notification_sink::NotificationSink,
    nth::nth,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Attribute,
        AttributeName,
        Entity,
        GeoProperty,
        Lossless,
        NgsiLdMediaType,
        Value,
        geometry::{Position, Shape},
    },
    query::geoquery,
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::Duration;

/// How long the endpoint is watched for a notification the Vehicle's creation must not send.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// Pins: a Subscription on the test's type with `geoQ` near;maxDistance==200 around (13.4, 52.52), watching
/// `location`, is not notified of a Vehicle created at (13.5, 52.52), 6.8 km away, and is notified once the Vehicle
/// moves to (13.4004, 52.52), 27 m away, with that `location`
/// Clause: 4.10, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9045_a_near_subscription_is_notified_when_a_vehicle_enters_its_reach() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .watched_attributes(["location"])
        .geo_q(geoquery::near_max(200, Shape::Point(Position::try_new(13.4, 52.52)?)).build()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .geo_property("location", Shape::Point(Position::try_new(13.5, 52.52)?))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    expect_that!(sink.count_after(1, QUIET_WINDOW).await?, eq(0));
    let patch = Attribute::from(GeoProperty::builder(Shape::Point(Position::try_new(13.4004, 52.52)?)).build()?).into_patch();
    broker
        .entities()
        .update_attribute(&vehicle_id, &"location".parse::<AttributeName>()?, patch)
        .send()
        .await?
        .done()?;
    let notifications = sink.wait_for_at_least(1, 1).await?;
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(
        notification.data().as_slice(),
        nth(
            0,
            has_attribute(
                "location",
                any_attribute()
                    .value_member(["type"], "Point")
                    .value_member(["coordinates", "0"], Value::Number("13.4004".parse()?))
            )
        )
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
