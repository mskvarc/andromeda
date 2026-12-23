//! An entity its source matched on an instance of another dataset is relayed with the instances the subscription names.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    subscribed_peer::register_subscribed_peer,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Property},
    query::q,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: A Subscription on broker A by type with `datasetId` of dataset a and q speed>10, over an inclusive
/// registration of broker B, notifies the subscriber of a Vehicle created on B whose default speed is 40 and whose
/// speed in dataset a is 5, with the speed of 5 alone, as it does for such a Vehicle created on A
/// Clause: 5.8.6, 5.8.1.4, 5.2.12
/// Recorded: `datasetId` selects the instances a notification includes and not those a q is decided on, so the
/// notification of the copy lacks the instance that met the q
#[gtest]
#[tokio::test]
async fn n_ntf_pay_7583_an_entity_matched_on_an_instance_the_copy_leaves_out_is_relayed() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let dataset = namespace.dataset_id("Dataset", "a")?;
    let subscription_id = namespace.subscription_id(1)?;
    register_subscribed_peer(&broker, &namespace, "Vehicle", None).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .dataset_ids([dataset.clone()])
        .q(q::attr("speed").gt(10))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;

    for (client, suffix, arrivals) in [(&broker, "a", 1), (&broker_b, "b", 2)] {
        let id = namespace.urn("Vehicle", suffix)?;
        let vehicle = Entity::builder()
            .id(id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 40)
            .property("speed", Property::builder(5).dataset_id(dataset.clone()))
            .build()?;
        client.entities().create(&vehicle).send().await?.done()?;
        let notification = sink.wait_for(1, arrivals).await?.entities(Lossless::Normalized)?;
        expect_that!(
            notification.data().as_slice(),
            elements_are![all!(has_id(&id), has_attribute("speed", any_attribute().value(5).dataset_id(dataset.clone())))]
        );
    }
    Ok(())
}
