//! A source that lost its copy is given another one though it deletes none.

use andromeda_test_suite::{
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    relayed_copy::placed_copy_id,
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::NgsiLdMediaType,
    query::q,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Update Subscription replacing q speed>10 with speed>50, at a source whose registration offers
/// `createSubscription` and `updateSubscription` and not `deleteSubscription` and that answers the update of its copy
/// 404, places a copy with the q speed>50 under another id and sends no deletion
/// Clause: 5.8.1.4, 5.8.2.4
/// Recorded: a source that offers no deletion is given no copy in place of one it holds, which it would keep; one that
/// answers 404 holds none, so a new copy leaves it with one
#[gtest]
#[tokio::test]
async fn n_sub_upd_7595_a_source_that_lost_its_copy_is_given_another_though_it_deletes_none() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    source
        .answer(Method::POST, "/s1/ngsi-ld/v1/subscriptions", source_answer::status(StatusCode::CREATED))
        .await?;
    let copies = |verb| SourceRequest::matching(verb, "/s1/ngsi-ld/v1/subscriptions/.+");
    source.answer_when(copies(Method::PATCH), source_answer::status(StatusCode::NOT_FOUND)).await?;
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([DistributedOperation::CreateSubscription, DistributedOperation::UpdateSubscription])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .q(q::attr("speed").gt(10))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let lost = placed_copy_id(&source, "s1", &vehicle_type).await?;

    let faster = SubscriptionFragment::builder().q(q::attr("speed").gt(50).build()?).build()?;
    broker.subscriptions().update(&subscription_id, &faster).send().await?;

    let placed = source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 2).await?;
    let [_, another] = placed.as_slice() else {
        return fail!("the source is sent two copies, not {}", placed.len());
    };
    let another = forwarded_body::subscription(another)?;
    expect_that!(another.id(), not(eq(&lost)));
    expect_that!(another.q().map(ToString::to_string), some(contains_substring(">50")));
    expect_that!(source.received_matching(&copies(Method::DELETE)).await?, is_empty());
    Ok(())
}
