//! A relayed Entity is reduced as a local one, and not sent when nothing is left of it.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    subscribed_peer::register_subscribed_peer,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Property},
    query::{EntitySplitting, projection::Projection},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: over an inclusive registration of broker B, a Subscription on broker A with pick fuel is notified once, of the
/// second of two Vehicles created on B, the first of which has no fuel. One with `splitEntities` and the `datasetId` a is
/// notified of the first Vehicle, which A holds a part of, with the speed B has and the range A has in the dataset a, and
/// without the instances of either broker in no dataset
/// Clause: 5.8.6, 4.21, 4.5.5
/// Recorded: a relayed notification is reduced by the `pick` and the `datasetId` of the local Subscription as one of a
/// local change is, and "If there are Entities in the data member of the Notification copy", it is forwarded
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9868_a_relayed_entity_is_reduced_as_a_local_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let (vehicle_type, dataset) = (namespace.entity_type("Vehicle")?, namespace.dataset_id("Dataset", "a")?);
    let vehicle = |n: u8| -> Result<_> { Ok(Entity::builder().id(namespace.urn("Vehicle", n)?).entity_type(vehicle_type.clone())) };
    let in_the_dataset = |value: i64| Property::builder(value).dataset_id(dataset.clone());
    let held_here = vehicle(1)?.property("range", 300).property("range", in_the_dataset(290)).build()?;
    broker.entities().create(&held_here).send().await?.done()?;
    register_subscribed_peer(&broker, &namespace, "Vehicle", None).await?;
    let (picking_id, split_id) = (namespace.subscription_id("pick")?, namespace.subscription_id("split")?);
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&picking_id)
        .subscription(&split_id);
    let endpoint = |name: &str| -> Result<_> { Ok(Endpoint::builder(sink.endpoint(name)?).accept(NgsiLdMediaType::Json).build()?) };
    let picking = Subscription::builder()
        .id(picking_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(endpoint("pick")?).pick("fuel".parse::<Projection>()?).build()?)
        .build()?;
    broker.subscriptions().create(&picking).send().await?;
    let split = Subscription::builder()
        .id(split_id.clone())
        .entities([vehicle_type.as_str()])
        .dataset_ids([dataset.clone()])
        .split_entities(EntitySplitting::Split)
        .notification(NotificationParams::builder(endpoint("split")?).build()?)
        .build()?;
    broker.subscriptions().create(&split).send().await?;

    let speeding = vehicle(1)?.property("speed", 40).property("speed", in_the_dataset(41)).build()?;
    broker_b.entities().create(&speeding).send().await?.done()?;
    let completed = sink.wait_for("split", 1).await?.entities(Lossless::Normalized)?;
    expect_that!(
        completed.data().as_slice(),
        elements_are![all!(
            has_attribute("speed", property().value(41).dataset_id(dataset.clone())),
            has_attribute("range", property().value(290).dataset_id(dataset.clone())),
            not(has_attribute("speed", property().value(40))),
            not(has_attribute("range", property().value(300))),
            lacks_attribute("fuel")
        )]
    );

    let fuelled = vehicle(2)?.property("fuel", 12).build()?;
    broker_b.entities().create(&fuelled).send().await?.done()?;
    let notified = sink.wait_for_at_least("pick", 1).await?;
    expect_that!(notified, len(eq(1)));
    let notification = notified.first().or_fail()?.projected_entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), elements_are![has_attribute("fuel", property().value(12))]);
    Ok(())
}
