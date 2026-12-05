//! A deleted attribute notified under a context with a default language is the Null.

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
    model::{AttributeName, Entity, NgsiLdMediaType},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// Pins: a Subscription to the deletion of Attributes of a type, notified as `application/json` under a
/// `jsonldContext` stored with `"@language": "fr"`, is notified of Delete Attribute of `temperature`, and the
/// notification holds `temperature` as the NGSI-LD Null, bare or as the value object `{"@value": "urn:ngsi-ld:null"}`,
/// never as a Property whose value is that object
/// Clause: 5.8.6, 4.5.0, JSON-LD 1.1 API section 6.3.2
///
/// Clause 5.8.6 notifies a deleted Attribute as the Null in place of the member. Under a default language compaction
/// writes the untagged Null as a value object, which expands to the same Null.
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9601_a_deleted_attribute_notified_under_a_context_with_a_default_language_is_the_null() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let entity_type = namespace.entity_type("Thermometer")?;
    let id = namespace.urn("Thermometer", "deleted")?;
    let thermometer = Entity::builder()
        .id(id.clone())
        .entity_type(entity_type.clone())
        .property("temperature", 21)
        .property("battery", 90)
        .build()?;
    broker.entities().create(&thermometer).send().await?.done()?;
    let subscription_id = namespace.subscription_id("deleted")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([entity_type.as_str()])
        .notification_triggers([NotificationTrigger::AttributeDeleted])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .maybe_jsonld_context(Some(french.url.clone()))
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    broker
        .entities()
        .delete_attribute(&id, &"temperature".parse::<AttributeName>()?)
        .send()
        .await?
        .done()?;
    let notification = sink.wait_for(1, 1).await?;
    let path = "$.data[0].temperature";
    expect_that!(
        &notification.body,
        any![
            json_equals(path, "urn:ngsi-ld:null"),
            json_equals(path, serde_json::json!({"@value": "urn:ngsi-ld:null"}))
        ]
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
