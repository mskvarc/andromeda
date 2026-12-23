//! A subscription with a language is notified of the change and of the deletion of a language property.

use andromeda_test_suite::{body_json::json_equals, broker, namespace::Namespace, notification_sink::NotificationSink, outcome::Done};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Attribute, AttributeName, Entity, LanguageMap, LanguageProperty, NgsiLdMediaType},
    query::language_filter::LanguageFilter,
    subscription::{ChangeReporting, Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use sonic_rs::json;

/// Pins: a Subscription with lang nl and `showChanges` to a Sign labelled north in en and noord in nl is notified of a
/// replacement by south in en alone as a Property with the value south, lang en and the `previousValue` noord, and of the
/// deletion of the label as a Property with the NGSI-LD Null, lang @none and the `previousValue` south
/// Clause: 4.15, 4.5.2.2, 4.5.18.2, 5.2.12, 5.2.14, 5.8.6
/// Recorded: a notification of the deletion holds no text as its `value`, and the previous value is the text the same
/// filter answered before the change
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9680_a_subscription_with_a_language_is_notified_of_a_change_and_of_a_deletion() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let sign_id = namespace.urn("Sign", 1)?;
    let sign_type = namespace.entity_type("Sign")?;
    let label: AttributeName = "label".parse()?;
    let sign = Entity::builder()
        .id(sign_id.clone())
        .entity_type(sign_type.clone())
        .language_property(
            "label",
            LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "north"), ("nl", "noord")])?),
        )
        .build()?;
    broker.entities().create(&sign).send().await?.done()?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([sign_type.as_str()])
        .watched_attributes(["label"])
        .notification_triggers([NotificationTrigger::AttributeUpdated, NotificationTrigger::AttributeDeleted])
        .lang("nl".parse::<LanguageFilter>()?)
        .notification(
            NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?)
                .show_changes(ChangeReporting::WithPrevious)
                .build()?,
        )
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let english = LanguageProperty::builder(LanguageMap::try_from_pairs([("en", "south")])?).build()?;
    broker
        .entities()
        .replace_attribute(&sign_id, &label, &Attribute::from(english))
        .send()
        .await?
        .done()?;
    let changed = sink.wait_for(1, 1).await?;
    expect_that!(
        &changed.body,
        json_equals(
            "$.data[0].label",
            json!({"type": "Property", "value": "south", "lang": "en", "previousValue": "noord"})
        )
    );
    broker.entities().delete_attribute(&sign_id, &label).send().await?.done()?;
    let deleted = sink.wait_for(1, 2).await?;
    expect_that!(
        &deleted.body,
        json_equals(
            "$.data[0].label",
            json!({"type": "Property", "value": "urn:ngsi-ld:null", "lang": "@none", "previousValue": "south"})
        )
    );
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
