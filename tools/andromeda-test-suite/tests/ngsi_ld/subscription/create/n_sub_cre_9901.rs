//! A Subscription notification written under an index term keyed `@none` is read as the notification.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    config::SuiteConfig,
    core_context::core_entry,
    namespace::Namespace,
    problem::answered,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, UncheckedDocument, headers::Accept, operation::CreateSubscription},
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType, RawJson},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use serde_json::{Value, json};
use url::Url;

/// The broker, writing its bodies as application/ld+json under the inline @context `definition` and the Core
/// @context.
fn under(broker: &BrokerClient, definition: &str) -> Result<BrokerClient> {
    Ok(broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(definition.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody))
}

/// Pins: Create Subscription as application/ld+json under a body @context defining `notif` for `notification` with
/// an `@index` container, with `notif` written as `{"@none": <notification>}`, answers 201, and Retrieve Subscription
/// answers the notification endpoint written
/// Clause: 5.5.7, 5.8.1.4, JSON-LD 1.1 API section 5.1.2 (Expansion Algorithm, step 13.8.3.7)
///
/// An index map keyed `@none` holds its value with no index, so the notification under the `@index` term expands to
/// exactly the notification node.
#[gtest]
#[tokio::test]
async fn n_sub_cre_9901_a_notification_under_an_index_term_keyed_none_is_read_as_the_notification() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let config = SuiteConfig::get()?;
    let unreachable = config.unreachable_origin().origin().ascii_serialization();
    let notify = Url::parse(&format!("{unreachable}/notify"))?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id("indexed")?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(notify.as_str()).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let index_term = under(
        &broker,
        r#"{"notif": {"@id": "https://uri.etsi.org/ngsi-ld/notification", "@container": "@index"}}"#,
    )?;
    // The model writes `notification` under its core term only, so the rendered notification is written as text in
    // the index map under the term.
    let rendered: Value = serde_json::from_str(&subscription.render().to_string())?;
    let indexed: RawJson = json!({"@none": rendered["notification"]}).to_string().parse()?;
    let document = UncheckedDocument::try_from(subscription.render())?
        .remove_member("notification")
        .set_member("notif", &indexed);
    let request = index_term.unchecked(&CreateSubscription { subscription: &subscription })?.document(&document);
    expect_that!(&index_term.send_unchecked(request).await, answered(StatusCode::CREATED));
    let created = broker
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .subscriptions()
        .retrieve(&subscription_id)
        .send()
        .await?;
    expect_that!(created.notification().endpoint().uri(), eq(&notify));
    broker.subscriptions().delete(&subscription_id).send().await?;
    Ok(())
}
