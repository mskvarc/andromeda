//! A notification under a subscription context with a base carries the stored identifiers.

use andromeda_test_suite::{
    attribute_matcher::relationship,
    base_identifiers::{BaseIdentifiers, base_document},
    body_json::json_equals,
    broker,
    entity_matcher::has_attribute,
    namespace::Namespace,
    notification_sink::{NotificationSink, ReceivedNotification},
    outcome::Done,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::ContextDelivery,
    model::{Attribute, AttributeName, Input, Lossless, NgsiLdMediaType, Relationship},
    subscription::{ChangeReporting, Endpoint, NotificationParams, NotificationTrigger, Subscription},
};
use url::Url;

/// The subscription `index`, which notifies the sink's endpoint `index` as `accept` states, with the previous object of
/// a change, and names `jsonld_context` as its @context when given.
fn subscription(
    namespace: &Namespace,
    ids: &BaseIdentifiers,
    endpoint: Url,
    index: u32,
    accept: NgsiLdMediaType,
    jsonld_context: Option<Url>,
) -> Result<Subscription<Input>> {
    Ok(Subscription::builder()
        .id(namespace.subscription_id(index)?)
        .entities([ids.entity_type.as_str()])
        .notification_triggers([NotificationTrigger::EntityCreated, NotificationTrigger::AttributeUpdated])
        .notification(
            NotificationParams::builder(Endpoint::builder(endpoint).accept(accept).build()?)
                .show_changes(ChangeReporting::WithPrevious)
                .build()?,
        )
        .maybe_jsonld_context(jsonld_context)
        .build()?)
}

/// Requires the notification of the change of `parent`, in the body of `update`, to write every identifier as stored,
/// byte for byte.
fn expect_update(ids: &BaseIdentifiers, update: &ReceivedNotification, label: &str) -> Result<()> {
    let body = &update.body;
    expect_that!(body, json_equals("$.data[0].id", ids.e1.as_str()), "{label}");
    expect_that!(body, json_equals("$.data[0].parent.object", ids.s1.as_str()), "{label}");
    expect_that!(body, json_equals("$.data[0].parent.previousObject", ids.e2.as_str()), "{label}");
    expect_that!(body, json_equals("$.data[0].owner.object", ids.e2.as_str()), "{label}");
    expect_that!(body, json_equals("$.data[0].owner.datasetId", ids.d1.to_string()), "{label}");
    let notification = update.entities(Lossless::Normalized)?;
    let entity = notification.data().first().or_fail()?;
    expect_that!(
        entity,
        has_attribute("parent", relationship().object(ids.s1.clone()).previous_object(ids.e2.clone())),
        "{label}"
    );
    Ok(())
}

/// Pins: Subscriptions to the shared type created under a body @context `[{"@base": <base>}, core]`, one notifying as
/// `application/json` and one as `application/ld+json`, and one created under the core @context naming a served
/// @context that sets `@base`, each notify twice, on the creation of the Entity and on Replace Attribute of `parent`
/// with the object `s1`, and the second notification carries `id`, `parent.object`, `parent.previousObject`,
/// `owner.object` and `owner.datasetId` as the stored URIs byte for byte
/// Clause: 5.8.1.4, 5.8.6, 5.13.1, 5.2.6
#[gtest]
#[tokio::test]
async fn n_ntf_pay_9242_a_notification_under_a_subscription_context_with_a_base_carries_stored_identifiers() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    contexts
        .serve("ctx/base.jsonld", &base_document(Some(ids.base())), Some("application/ld+json"))
        .await?;
    let body_context = broker.with_context(ids.body_context()?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let json = subscription(&namespace, &ids, sink.endpoint(1)?, 1, NgsiLdMediaType::Json, None)?;
    body_context.subscriptions().create(&json).send().await?;
    let json_ld = subscription(&namespace, &ids, sink.endpoint(2)?, 2, NgsiLdMediaType::JsonLd, None)?;
    body_context.subscriptions().create(&json_ld).send().await?;
    let referenced = subscription(
        &namespace,
        &ids,
        sink.endpoint(3)?,
        3,
        NgsiLdMediaType::Json,
        Some(contexts.url("ctx/base.jsonld")?),
    )?;
    broker.subscriptions().create(&referenced).send().await?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    for endpoint in 1..=3 {
        sink.wait_for_at_least(endpoint, 1).await?;
    }
    let replacement = Attribute::from(Relationship::builder(ids.s1.clone()).build()?);
    broker
        .entities()
        .replace_attribute(&ids.e1, &"parent".parse::<AttributeName>()?, &replacement)
        .send()
        .await?
        .done()?;
    for endpoint in 1..=3 {
        sink.wait_for_at_least(endpoint, 2).await?;
        let received = sink.received(endpoint).await?;
        expect_that!(received, len(eq(2)), "endpoint {endpoint}");
        expect_update(&ids, received.get(1).or_fail()?, &format!("endpoint {endpoint}"))?;
    }
    for index in 1..=3 {
        broker.subscriptions().delete(&namespace.subscription_id(index)?).send().await?;
    }
    Ok(())
}
