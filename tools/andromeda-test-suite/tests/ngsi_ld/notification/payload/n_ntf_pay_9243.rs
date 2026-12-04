//! A notification of a `JsonProperty` array under a subscription context that sends the Entity through the processor
//! carries json and previous json as written.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    json_literal_contexts::{Route, Terms, stored_context},
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Attribute, Entity, JsonProperty, NgsiLdMediaType, RawJson},
    subscription::{ChangeReporting, Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use serde_json::json;

/// Pins: a Subscription with `showChanges` whose `jsonldContext` is a stored @context giving the term of the
/// `JsonProperty` an `@nest` target, so the current state and the previous state of the touched Attribute are each
/// compacted by the processor, notified of Replace Attribute from `[{"code": "a"}]` to `[]` and back, sends two
/// notifications whose `json` and `previousJson` are `[]` and `[{"code": "a"}]`, then `[{"code": "a"}]` and `[]`, as
/// written
/// Clause: 4.5.24.2, 5.5.7, 5.8.6, 4.6.4
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9243_a_notification_of_a_json_property_array_carries_json_and_previous_json_as_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let device_id = namespace.urn("Device", 1)?;
    let device_type = namespace.entity_type("Device")?;
    let subscription_id = namespace.subscription_id(1)?;
    let tickets = namespace.attribute("literal")?;
    let coded = r#"[{"code": "a"}]"#.parse::<RawJson>()?;
    let emptied = "[]".parse::<RawJson>()?;
    let context = stored_context(&broker, &namespace, Route::NestedLiteral, Terms::None).await?;
    let device = Entity::builder()
        .id(device_id.clone())
        .entity_type(device_type.clone())
        .json_property(tickets.as_str(), JsonProperty::builder(coded.clone()))
        .build()?;
    broker.entities().create(&device).send().await?.done()?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([device_type.as_str()])
        .watched_attributes([tickets.as_str()])
        .notification_triggers([NotificationTrigger::AttributeUpdated])
        .notification(
            NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?)
                .show_changes(ChangeReporting::WithPrevious)
                .build()?,
        )
        .maybe_jsonld_context(Some(context.url.clone()))
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    for (replacement, count) in [(emptied, 1), (coded, 2)] {
        broker
            .entities()
            .replace_attribute(&device_id, &tickets, &Attribute::from(JsonProperty::builder(replacement).build()?))
            .send()
            .await?
            .done()?;
        sink.wait_for_at_least(1, count).await?;
    }
    let received = sink.received(1).await?;
    expect_that!(received, len(eq(2)));
    let json_path = format!("$.data[0].{tickets}.json");
    let previous_path = format!("$.data[0].{tickets}.previousJson");
    let first = &received.first().or_fail()?.body;
    expect_that!(first, json_equals(&json_path, json!([])));
    expect_that!(first, json_equals(&previous_path, json!([{"code": "a"}])));
    let second = &received.get(1).or_fail()?.body;
    expect_that!(second, json_equals(&json_path, json!([{"code": "a"}])));
    expect_that!(second, json_equals(&previous_path, json!([])));
    broker.subscriptions().delete(&subscription_id).send().await?;
    broker.entities().delete(&device_id).send().await?.done()?;
    Ok(())
}
