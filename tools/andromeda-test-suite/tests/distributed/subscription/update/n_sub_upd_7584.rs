//! An update that splits entities takes the filters from the copy placed before it.

use andromeda_test_suite::{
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
    query::{EntitySplitting, q},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: A Subscription on broker A by type with q colour=="red" and `splitEntities` false, over an inclusive
/// registration of broker B, is updated to `splitEntities` true; a Vehicle created on B with a speed alone, whose
/// colour red broker A holds, is then notified
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.6, 5.5.8
/// Recorded: clause 5.8.1.4 removes `q` from the updated Subscription, and an update leaves a member it does not name as
/// it is, so the copy loses the q it was placed with only when the update names it as the NGSI-LD Null
#[gtest]
#[tokio::test]
async fn n_sub_upd_7584_an_update_that_splits_entities_takes_the_q_from_the_copy() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    register_subscribed_peer(&broker, &namespace, "Vehicle", None).await?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("b")?)
        .subscription(&subscription_id);
    let here = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("colour", "red")
        .build()?;
    broker.entities().create(&here).send().await?.done()?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .q(q::attr("colour").eq("red"))
        .split_entities(EntitySplitting::Whole)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let split = SubscriptionFragment::builder().split_entities(EntitySplitting::Split).build()?;
    broker.subscriptions().update(&subscription_id, &split).send().await?;

    let there = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type)
        .property("speed", 40)
        .build()?;
    broker_b.entities().create(&there).send().await?.done()?;
    let notification = sink.wait_for(1, 1).await?.entities(Lossless::Normalized)?;
    expect_that!(notification.data().as_slice(), elements_are![has_id(&vehicle_id)]);
    Ok(())
}
