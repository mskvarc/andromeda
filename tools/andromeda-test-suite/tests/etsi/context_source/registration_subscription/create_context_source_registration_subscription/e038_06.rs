//! A Context Source Registration Subscription created without an `expiresAt` stays active (clause 5.11.2).

use crate::{
    entity_operations::ld_json_body_client,
    registration_subscription_operations::{expect_registration_subscription_created, registration_subscription_json},
    subscription_payloads::building_registration_subscription,
};
use andromeda_test_suite::{broker, namespace::Namespace, notification_sink::NotificationSink, teardown::AnyAnswer, vocabulary::Vocabulary};
use googletest::prelude::*;
use ngsi_ld::{
    model::NgsiLdMediaType,
    subscription::{Activation, SubscriptionId},
};
use sonic_rs::{JsonValueTrait, json};
use std::time::Duration;
use tokio::time::sleep;

/// Pins: Check that one can create a context source registration subscription without an expiresAt member and it
/// will be considered as perpetual
/// Clause: 5.11.2
#[gtest]
#[tokio::test]
async fn e038_06_01_create_context_source_registration_subscription_without_expires_at_member() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let vocabulary = Vocabulary::register(&broker, &namespace, &["Building"]).await?;
    let sink = NotificationSink::start().await?;
    let id: SubscriptionId = namespace.urn_text("Subscription", 1).parse()?;
    let uri = sink.endpoint(1)?;
    let subscription = building_registration_subscription(Some(id.clone()), &uri, Activation::Unspecified, None)?;
    let _subscription = expect_registration_subscription_created(&ld_json_body_client(&broker, &vocabulary)?, &subscription, &uri).await?;
    sleep(Duration::from_secs(10)).await;

    let body = registration_subscription_json(&broker.with_accept(NgsiLdMediaType::Json), &id).await?;
    expect_that!(body.get("status"), some(eq(&json!("active"))));

    broker.registration_subscriptions().delete(&id).send().await.any_answer();
    Ok(())
}
