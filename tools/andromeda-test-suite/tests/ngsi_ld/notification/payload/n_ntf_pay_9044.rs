//! A geometry is notified with its id.

use andromeda_test_suite::{
    attribute_matcher::geo_property,
    broker,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Entity,
        Lossless,
        NgsiLdMediaType,
        RawJson,
        geometry::{Geometry, Position, Shape},
    },
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Creating a Vehicle whose `GeoProperty` location is the Point 1.5, 2.5 written with the member `id` holding a
/// Geometry URN notifies location as that Point with that `id`
/// Clause: 4.4, 4.6.4, 4.7.1, 5.3.1
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9044_a_geometry_is_notified_with_its_id() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let subscription_id = namespace.subscription_id(1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", "geometry-id-notified")?;
    let geometry_id = namespace.urn("Geometry", "depot")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let depot = Geometry::from(Shape::Point(Position::try_new(1.5, 2.5)?))
        .with_foreign_member("id".parse()?, sonic_rs::to_string(geometry_id.as_str())?.parse::<RawJson>()?);
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .geo_property("location", depot.clone())
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;
    let notifications = sink.wait_for_at_least(1, 1).await?;
    expect_that!(notifications, len(eq(1)));
    let notification = notifications.first().or_fail()?.entities(Lossless::Normalized)?;
    expect_that!(
        notification.data().as_slice(),
        elements_are![all!(has_id(&vehicle_id), has_attribute("location", geo_property().geometry(depot)))]
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
