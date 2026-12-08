//! A receiver info user agent reaches the endpoint alone.

use andromeda_test_suite::{broker, broker_user_agent, namespace::Namespace, notification_sink::NotificationSink, outcome::Done};
use googletest::prelude::*;
use http::HeaderValue;
use ngsi_ld::{
    model::{Entity, NgsiLdMediaType, Value},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: A notification of a Subscription whose endpoint `receiverInfo` holds the key User-Agent reaches the endpoint
/// with exactly one `User-Agent`, equal to its value
/// Clause: 5.2.22, 6.3.8
/// Recorded: the broker names itself only where the request names no `User-Agent`, so the receiver's value replaces
/// the broker's rather than joining it (IETF RFC 9110 section 10.1.5 allows one field)
#[gtest]
#[tokio::test]
async fn n_ntf_dlv_9014_a_receiver_info_user_agent_reaches_the_endpoint_alone() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let subscription_id = namespace.subscription_id("receiver-user-agent")?;
    let building_type = namespace.entity_type("Building")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([building_type.as_str()])
        .notification(
            NotificationParams::builder(
                Endpoint::builder(sink.endpoint("receiver-user-agent")?)
                    .accept(NgsiLdMediaType::Json)
                    .receiver_info("User-Agent", "receiver-chosen/1")
                    .build()?,
            )
            .build()?,
        )
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let building = Entity::builder()
        .id(namespace.urn("Building", "receiver-user-agent")?)
        .entity_type(building_type.clone())
        .property("temperature", Value::Number("21.5".parse()?))
        .build()?;
    broker.entities().create(&building).send().await?.done()?;
    let received = sink.wait_for("receiver-user-agent", 1).await?;
    let chosen = HeaderValue::from_static("receiver-chosen/1");
    expect_that!(broker_user_agent::recorded(&received.headers), elements_are![eq(&chosen)]);
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
