//! A near subscription is notified through a dataset instance of `location`.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, notification_sink::NotificationSink, nth::nth, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Entity,
        GeoProperty,
        Lossless,
        NgsiLdMediaType,
        geometry::{Position, Shape},
    },
    query::geoquery,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: a Subscription on the test's type with `geoQ` near;maxDistance==200 around (13.4, 52.52) is notified of a
/// Vehicle whose default `location` is at (13.5, 52.52), 6.8 km away, and whose `location` instance with a
/// `datasetId` is at (13.4, 52.52)
/// Clause: 4.10, 5.7.2.4, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9048_a_near_subscription_is_notified_through_a_dataset_instance_of_location() -> Result<()> {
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
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .geo_property("location", Shape::Point(Position::try_new(13.5, 52.52)?))
        .geo_property(
            "location",
            GeoProperty::builder(Shape::Point(Position::try_new(13.4, 52.52)?)).dataset_id(namespace.dataset_id("Dataset", "here")?),
        )
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let notifications = sink.wait_for_at_least(1, 1).await?;
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), nth(0, has_id(&vehicle_id)));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
