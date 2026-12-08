//! A notification carries exactly one user agent, the broker's.

use andromeda_test_suite::{broker, broker_user_agent, namespace::Namespace, notification_sink::NotificationSink, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, NgsiLdMediaType, Value},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: A notification of a Subscription whose endpoint names no `User-Agent` in its `receiverInfo` reaches the
/// endpoint with exactly one `User-Agent`, `andromeda/` and the release the broker reports
/// Clause: 6.3.8
/// Recorded: IETF RFC 9110 section 10.1.5 says a user agent should send a `User-Agent` field, and the broker names
/// itself with its release; the clause defines no value for it
#[gtest]
#[tokio::test]
async fn n_ntf_dlv_9013_a_notification_carries_exactly_one_user_agent_the_brokers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let expected = broker_user_agent::expected(&broker).await?;
    let subscription_id = namespace.subscription_id("user-agent")?;
    let building_type = namespace.entity_type("Building")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([building_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint("user-agent")?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let building = Entity::builder()
        .id(namespace.urn("Building", "user-agent")?)
        .entity_type(building_type.clone())
        .property("temperature", Value::Number("21.5".parse()?))
        .build()?;
    broker.entities().create(&building).send().await?.done()?;
    let received = sink.wait_for("user-agent", 1).await?;
    expect_that!(broker_user_agent::recorded(&received.headers), elements_are![eq(&expected)]);
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
