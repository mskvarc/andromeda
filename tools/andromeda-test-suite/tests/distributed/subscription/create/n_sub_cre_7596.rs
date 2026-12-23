//! A source that refuses a copy is asked to delete what it may hold of it.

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
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: Create Subscription over a matching registration whose source answers the copy 403 answers 201, and the
/// source is then sent one deletion, of the copy it was sent, and no further copy
/// Clause: 5.8.1.4, 5.8.5.4
/// Recorded: a source can refuse a copy it holds from an earlier request that got no answer, since credentials are
/// checked before the id is looked up, so Andromeda deletes there what it refused
#[gtest]
#[tokio::test]
async fn n_sub_cre_7596_a_source_that_refuses_a_copy_is_asked_to_delete_it() -> Result<()> {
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

    let sent = source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 1).await?;
    let [copy] = sent.as_slice() else {
        return fail!("the source is sent one copy, not {}", sent.len());
    };
    let refused = forwarded_body::subscription(copy)?.id().clone();
    let deleted = source
        .wait_for_on(Method::DELETE, &format!("/s1/ngsi-ld/v1/subscriptions/{refused}"), 1)
        .await?;
    verify_that!(deleted, len(eq(1)))
}
