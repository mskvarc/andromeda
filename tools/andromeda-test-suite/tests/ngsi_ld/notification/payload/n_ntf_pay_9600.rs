//! A notification under a subscription context with a default language holds the unitCode as a value object.

use andromeda_test_suite::{
    body_json::json_equals,
    broker,
    json_literal_contexts::{Route, Terms, stored_context},
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
};
use cefact_units::UnitCode;
use googletest::prelude::*;
use ngsi_ld::{
    model::{Entity, NgsiLdMediaType, Property},
    subscription::{Endpoint, NotificationParams, NotificationTrigger, Subscription},
};

/// Pins: a Subscription to the creation of a type, notified as `application/json` under a `jsonldContext` stored with
/// `"@language": "fr"`, is notified of an Entity created with a Property whose `unitCode` is `CEL`, and the
/// notification holds the `unitCode` as the value object `{"@value": "CEL"}`, compacted under the subscription's
/// @context rather than the Core @context alone
/// Clause: 5.8.1.4, 5.5.7, Table 5.2.5-1, JSON-LD 1.1 API section 6.3.2
///
/// Under the Core @context alone the code compacts bare, so the value object shows the notification compacted under
/// the subscription's @context, whose default language keeps an untagged string a value object.
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9600_a_notification_under_a_context_with_a_default_language_holds_the_unit_code_as_a_value_object() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let french = stored_context(&broker, &namespace, Route::Walk, Terms::Language).await?;
    let entity_type = namespace.entity_type("Thermometer")?;
    let subscription_id = namespace.subscription_id("language")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([entity_type.as_str()])
        .notification_triggers([NotificationTrigger::EntityCreated])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .maybe_jsonld_context(Some(french.url.clone()))
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let thermometer = Entity::builder()
        .id(namespace.urn("Thermometer", "language")?)
        .entity_type(entity_type)
        .property("temperature", Property::builder(21).unit_code(UnitCode::Cel))
        .build()?;
    broker.entities().create(&thermometer).send().await?.done()?;
    let notification = sink.wait_for(1, 1).await?;
    expect_that!(
        &notification.body,
        json_equals("$.data[0].temperature.unitCode", serde_json::json!({"@value": "CEL"}))
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
