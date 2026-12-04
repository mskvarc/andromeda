//! A Subscription whose q names a number is notified of a JSON literal holding it.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, notification_sink::NotificationSink, outcome::Done, value::json_literal};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, Lossless, NgsiLdMediaType, Value},
    query::q,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: a Subscription on the test's type with q level==5 is notified of a Gauge created with `level` the JSON
/// literal 5, and of no Gauge created with `level` the JSON literal 2
/// Clause: 4.9, 4.5.2, 5.8.1, 5.8.6
///
/// The target value data type of a JSON literal is the type of the JSON it holds, so the literal 5 is the Number 5.
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9650_a_subscription_whose_q_names_a_number_is_notified_of_a_json_literal_holding_it() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let gauge_type = namespace.entity_type("Gauge")?;
    let two_id = namespace.urn("Gauge", "two")?;
    let five_id = namespace.urn("Gauge", "five")?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([gauge_type.as_str()])
        .q(q::attr("level").eq(5).build()?)
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    for (id, level) in [(&two_id, 2), (&five_id, 5)] {
        let gauge = Entity::builder()
            .id(id.clone())
            .entity_type(gauge_type.clone())
            .property("level", json_literal(Value::from(level)))
            .build()?;
        broker.entities().create(&gauge).send().await?.done()?;
    }
    let notifications = sink.wait_for_at_least(1, 1).await?;
    let mut notified = Vec::new();
    for notification in &notifications {
        notified.extend(notification.entities(Lossless::Normalized)?.data().iter().cloned());
    }
    expect_that!(notified.as_slice(), elements_are![has_id(&five_id)]);
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
