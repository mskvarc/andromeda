//! Every subscription registration and context write answering 204 carries no content length.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    hosted_context::HostedContext,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::no_content,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType},
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Update and Delete Subscription, Update and Delete Context Source Registration Subscription, Update and Delete
/// Context Source Registration, and Delete @context each answer 204 with no body and no Content-Length header
/// Clause: 6.3.6, 6.9.3.2, 6.9.3.3, 6.11.3.2, 6.11.3.3, 6.13.3.2, 6.13.3.3, 6.30.3.2
#[gtest]
#[tokio::test]
async fn n_cmn_hdr_9139_every_subscription_registration_and_context_write_answering_204_carries_no_content_length() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let responses = broker.with_responses();
    let sink = NotificationSink::start().await?;
    let building_type = namespace.entity_type("Building")?;
    let subscription_id = namespace.subscription_id(1)?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([building_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let fragment = SubscriptionFragment::builder().description("after").build()?;
    let answer = responses.subscriptions().update(&subscription_id, &fragment).send().await;
    expect_that!(&answer, no_content(), "Update Subscription");
    let answer_2 = responses.subscriptions().delete(&subscription_id).send().await;
    expect_that!(&answer_2, no_content(), "Delete Subscription");
    let registration_subscription_id = namespace.subscription_id(2)?;
    let registration_subscription = Subscription::registration_builder()
        .id(registration_subscription_id.clone())
        .entities([building_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(2)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.registration_subscriptions().create(&registration_subscription).send().await?;
    let registration_fragment = SubscriptionFragment::registration_builder().description("after").build()?;
    let answer_3 = responses
        .registration_subscriptions()
        .update(&registration_subscription_id, &registration_fragment)
        .send()
        .await;
    expect_that!(&answer_3, no_content(), "Update Context Source Registration Subscription");
    let answer_4 = responses.registration_subscriptions().delete(&registration_subscription_id).send().await;
    expect_that!(&answer_4, no_content(), "Delete Context Source Registration Subscription");
    let source = ContextSource::start().await?;
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(source.root_endpoint()?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(building_type).with_id(namespace.urn("Building", 1)?)])
            .build()?])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // A registration left behind by a failed assertion would hold back a later test's registration of the same
    // endpoint through the cooldown its failed forwards open.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let changed = RegistrationFragment::builder().description("after").build()?;
    let answer_5 = responses.registrations().update(&registration_id, &changed).send().await;
    expect_that!(&answer_5, no_content(), "Update Context Source Registration");
    let answer_6 = responses.registrations().delete(&registration_id).send().await;
    expect_that!(&answer_6, no_content(), "Delete Context Source Registration");
    let context = Context::Single(ContextEntry::Inline(
        format!(r#"{{"A1": "urn:ngsi-ld:attributes:{namespace}-A1"}}"#).parse::<InlineContext>()?,
    ));
    let hosted = HostedContext::add(&broker, &context).await?;
    let answer_7 = responses.contexts().delete(&hosted.id).send().await;
    expect_that!(&answer_7, no_content(), "Delete @context");
    Ok(())
}
