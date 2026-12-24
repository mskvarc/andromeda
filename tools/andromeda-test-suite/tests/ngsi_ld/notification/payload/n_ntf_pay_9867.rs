//! A subscription dataset id narrows the location as any Attribute.

use andromeda_test_suite::{
    attribute_matcher::{geo_property, property},
    broker,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{
        Entity,
        GeoProperty,
        Lossless,
        NgsiLdMediaType,
        Property,
        geometry::{Position, Shape},
    },
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: the creation of a Vehicle with a location and a speed, each with an instance without a `datasetId` and one of the
/// dataset gps, notifies a Subscription with the `datasetId` gps of the location and the speed of that dataset alone, and
/// one with the `datasetId` of a third dataset of neither
/// Clause: 5.8.6, 5.2.12, 4.5.5
/// Recorded: "only the Attribute instances are to be included that match the datasetId member in Subscription", which
/// makes no exception for the geo-properties of clause 5.2.4; clause 5.7.2.4 reads alike for a Query
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9867_a_dataset_id_narrows_the_location_as_any_attribute() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (gps, other) = (namespace.dataset_id("Dataset", "gps")?, namespace.dataset_id("Dataset", "other")?);
    let mut cleanups = Vec::new();
    for (name, dataset) in [("gps", &gps), ("other", &other)] {
        let subscription = Subscription::builder()
            .id(namespace.subscription_id(name)?)
            .entities([vehicle_type.as_str()])
            .dataset_ids([dataset.clone()])
            .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(name)?).accept(NgsiLdMediaType::Json).build()?).build()?)
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        cleanups.push(Cleanup::of(&broker).subscription_of(&subscription));
    }

    let measured = Shape::Point(Position::try_new(8.68, 49.4)?);
    let vehicle = Entity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .geo_property("location", Shape::Point(Position::try_new(13.4, 52.52)?))
        .geo_property("location", GeoProperty::builder(measured.clone()).dataset_id(gps.clone()))
        .property("speed", 40)
        .property("speed", Property::builder(41).dataset_id(gps.clone()))
        .build()?;
    broker.entities().create(&vehicle).send().await?.done()?;

    let narrowed = sink.wait_for("gps", 1).await?.entities(Lossless::Normalized)?;
    expect_that!(
        narrowed.data().as_slice(),
        elements_are![all!(
            has_attribute("location", geo_property().geometry(measured).dataset_id(gps.clone())),
            has_attribute("speed", property().value(41).dataset_id(gps))
        )]
    );
    let emptied = sink.wait_for("other", 1).await?.entities(Lossless::Normalized)?;
    expect_that!(
        emptied.data().as_slice(),
        elements_are![all!(lacks_attribute("location"), lacks_attribute("speed"))]
    );
    Ok(())
}
