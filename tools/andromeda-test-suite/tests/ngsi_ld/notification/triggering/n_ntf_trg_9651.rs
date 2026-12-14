//! A Subscription is notified of a literal by the data type its own datatype gives it.

use andromeda_test_suite::{broker, identity_matcher::has_id, namespace::Namespace, notification_sink::NotificationSink, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Datatype, DateTime, Entity, Lossless, NgsiLdMediaType, Property, TypedValue, Value, VocabTerm},
    query::q,
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::Duration;

/// How long a Subscription that matches nothing is watched for a notification.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

/// The value `text` typed as `datatype`.
fn typed(datatype: &str, text: &str) -> Result<Value> {
    Ok(Value::Typed(TypedValue::try_new(Datatype::from(datatype.parse::<VocabTerm>()?), text)?))
}

/// Pins: a Subscription with q testedAt>2023-12-31T00:00:00Z is notified of a Counter created with testedAt
/// "2024-01-01T00:00:00Z" typed `DateTime` beside `valueType` Timestamp and of none created with "2023-01-01T00:00:00Z";
/// one with q count==4 is notified of a Counter created with count "4" typed xsd:integer beside `valueType` Count, and
/// one with q count=="4" of none
/// Clause: 4.5.2, 4.9, 5.8.1, 5.8.6
#[gtest]
#[tokio::test]
async fn n_ntf_trg_9651_a_subscription_is_notified_of_a_literal_by_its_own_datatype() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let counter_type = namespace.entity_type("Counter")?;
    let early_id = namespace.urn("Counter", "early")?;
    let late_id = namespace.urn("Counter", "late")?;
    let counted_id = namespace.urn("Counter", "counted")?;
    let filters = [
        q::attr("testedAt").gt("2023-12-31T00:00:00Z".parse::<DateTime>()?).build()?,
        q::attr("count").eq(4).build()?,
        q::attr("count").eq("4").build()?,
    ];
    let mut subscription_ids = Vec::new();
    for (endpoint, filter) in (1..).zip(filters) {
        let subscription_id = namespace.subscription_id(endpoint)?;
        let subscription = Subscription::builder()
            .id(subscription_id.clone())
            .entities([counter_type.as_str()])
            .q(filter)
            .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(endpoint)?).accept(NgsiLdMediaType::Json).build()?).build()?)
            .build()?;
        broker.subscriptions().create(&subscription).send().await?;
        subscription_ids.push(subscription_id);
    }
    for (id, tested_at) in [(&early_id, "2023-01-01T00:00:00Z"), (&late_id, "2024-01-01T00:00:00Z")] {
        let counter = Entity::builder()
            .id(id.clone())
            .entity_type(counter_type.clone())
            .property("testedAt", Property::builder(typed("DateTime", tested_at)?).value_type("Timestamp".parse()?))
            .build()?;
        broker.entities().create(&counter).send().await?.done()?;
    }
    let counted = Entity::builder()
        .id(counted_id.clone())
        .entity_type(counter_type.clone())
        .property(
            "count",
            Property::builder(typed("http://www.w3.org/2001/XMLSchema#integer", "4")?).value_type("Count".parse()?),
        )
        .build()?;
    broker.entities().create(&counted).send().await?.done()?;
    let mut notified = Vec::new();
    for notification in &sink.wait_for_at_least(1, 1).await? {
        notified.extend(notification.entities(Lossless::Normalized)?.data().iter().cloned());
    }
    expect_that!(notified.as_slice(), elements_are![has_id(&late_id)]);
    let mut counted_notified = Vec::new();
    for notification in &sink.wait_for_at_least(2, 1).await? {
        counted_notified.extend(notification.entities(Lossless::Normalized)?.data().iter().cloned());
    }
    expect_that!(counted_notified.as_slice(), elements_are![has_id(&counted_id)]);
    expect_that!(sink.count_after(3, QUIET_WINDOW).await?, eq(0));
    for subscription_id in &subscription_ids {
        broker.subscriptions().delete(subscription_id).send().await?;
    }
    Ok(())
}
