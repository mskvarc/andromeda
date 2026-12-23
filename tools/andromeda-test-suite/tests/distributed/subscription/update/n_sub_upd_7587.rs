//! A copy whose source is unavailable when it is to be replaced goes on notifying until the source has another.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    core_context::core_context,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{notification_body, placed_copy_id, relay},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Entity, NgsiLdMediaType},
    query::q,
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// Pins: Update Subscription replacing q speed>10 with speed>50, at a source whose registration does not offer
/// `updateSubscription` and that answers the copy to take the first one's place 503, deletes no copy; a notification
/// of the first copy holding a Vehicle of speed 20 and one of speed 60 is relayed with the one of speed 60; the next
/// Update Subscription places the copy under the id it was refused under, with q speed>50, and then deletes the first
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.6
/// Recorded: a 503 leaves open whether the source takes the copy another time, and the source goes on notifying under
/// the copy it holds, by the q the subscriber replaced, so Andromeda decides the q on what it notifies until then
#[gtest]
#[tokio::test]
async fn n_sub_upd_7587_a_copy_whose_source_is_unavailable_goes_on_notifying_until_it_is_replaced() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    source
        .answer_in_turn(
            || Mock::given(method("POST")).and(path("/s1/ngsi-ld/v1/subscriptions")),
            [StatusCode::CREATED, StatusCode::SERVICE_UNAVAILABLE, StatusCode::CREATED]
                .map(source_answer::status)
                .to_vec(),
        )
        .await?;
    let deletions = || SourceRequest::matching(Method::DELETE, "/s1/ngsi-ld/v1/subscriptions/.+");
    source.answer_when(deletions(), source_answer::status(StatusCode::NO_CONTENT)).await?;
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::CreateSubscription, DistributedOperation::DeleteSubscription])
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
    let first_copy = placed_copy_id(&source, "s1", &vehicle_type).await?;

    let faster = SubscriptionFragment::builder().q(q::attr("speed").gt(50).build()?).build()?;
    broker.subscriptions().update(&subscription_id, &faster).send().await?;
    source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 2).await?;
    expect_that!(source.received_matching(&deletions()).await?, is_empty());
    let (slow, fast) = (namespace.urn("Vehicle", "slow")?, namespace.urn("Vehicle", "fast")?);
    let data = [(&slow, 20), (&fast, 60)]
        .into_iter()
        .map(|(id, speed)| {
            Ok(Entity::output_builder()
                .id(id.clone())
                .entity_type(vehicle_type.clone())
                .property("speed", speed)
                .build()?)
        })
        .collect::<Result<Vec<_>>>()?;
    let answer = relay(
        &broker,
        &APPLICATION_LD_JSON,
        &notification_body(&namespace, &first_copy, data, core_context()?)?,
    )
    .await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let relayed = sink.wait_for_at_least_where(1, &[BodyPattern::Contains(fast.to_string())], 1).await?;
    expect_that!(relayed, len(eq(1)));
    expect_that!(sink.received_where(1, &[BodyPattern::Contains(slow.to_string())]).await?, is_empty());

    let described = SubscriptionFragment::builder().description("marker-two").build()?;
    broker.subscriptions().update(&subscription_id, &described).send().await?;
    let withdrawn = source
        .wait_for_on(Method::DELETE, &format!("/s1/ngsi-ld/v1/subscriptions/{first_copy}"), 1)
        .await?;
    expect_that!(withdrawn, len(eq(1)));
    let placed = source.received_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions").await?;
    let [_, refused, taken] = placed.as_slice() else {
        return fail!("the source is sent three copies, not {}", placed.len());
    };
    let (refused, taken) = (forwarded_body::subscription(refused)?, forwarded_body::subscription(taken)?);
    expect_that!(taken.id(), eq(refused.id()));
    expect_that!(taken.id(), not(eq(&first_copy)));
    expect_that!(taken.q().map(ToString::to_string), some(contains_substring(">50")));
    Ok(())
}
