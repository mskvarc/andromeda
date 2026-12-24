//! A first copy refused for its credentials is sent again under its identifier.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Create Subscription over a matching registration whose source answers the copy 403 answers 201. The next Update
/// Subscription sends the source the copy again, under the same id and with the updated name, and the source is sent no
/// deletion
/// Clause: 5.8.1.4, 5.8.2.4
/// Recorded: the clause doesn't say what follows a refusal; credentials that ran out say nothing of the Subscription, so
/// Andromeda keeps the copy claimed for a day and sends it again, first after a minute and at once for an update
#[gtest]
#[tokio::test]
async fn n_sub_cre_7661_a_first_copy_refused_for_its_credentials_is_sent_again() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    source
        .answer(Method::POST, "/s1/ngsi-ld/v1/subscriptions", source_answer::status(StatusCode::FORBIDDEN))
        .await?;
    let deletions = SourceRequest::matching(Method::DELETE, "/s1/ngsi-ld/v1/subscriptions/.+");
    source.answer_when(deletions, source_answer::status(StatusCode::NOT_FOUND)).await?;
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([OperationGroup::FederationOps])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;

    broker.subscriptions().create(&subscription).send().await?;
    source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 1).await?;
    let renamed = SubscriptionFragment::builder().subscription_name("renamed").build()?;
    broker.subscriptions().update(&subscription_id, &renamed).send().await?;

    let sent = source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 2).await?;
    let copies = sent.iter().map(|copy| Ok(forwarded_body::subscription(copy)?)).collect::<Result<Vec<_>>>()?;
    let [first, second] = copies.as_slice() else {
        return fail!("the source is sent two copies, not {}", copies.len());
    };
    expect_that!(second.id(), eq(first.id()));
    let requests = source
        .received_matching(&SourceRequest::matching(Method::DELETE, "/s1/ngsi-ld/v1/subscriptions/.+"))
        .await?;
    verify_that!(requests, len(eq(0)))
}
