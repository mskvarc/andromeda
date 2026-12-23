//! A copy and the one that takes its place never both reach the subscriber.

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
    relayed_copy::{notification_body_numbered, placed_copy_id, relay},
    source_answer,
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{APPLICATION_LD_JSON, Entity, NgsiLdMediaType},
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationManagementInfo},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};
use std::time::Duration;
use wiremock::{
    Mock,
    matchers::{method, path},
};

/// The `management.timeout` of the registration.
const FORWARDING_TIMEOUT_MS: u32 = 1_000;

/// When the source answers the second copy, past the timeout of its registration.
const ANSWERS_AFTER: Duration = Duration::from_secs(60);

/// Pins: Update Subscription at a source whose registration does not offer `updateSubscription` and that answers the
/// copy to take the first one's place later than its `management.timeout`; a notification of the new copy is answered
/// 200 and relayed, and one of the first copy sent after it is answered 404 and not relayed
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.6
/// Recorded: a source that notifies under the new copy holds both and notifies each change under both, so Andromeda
/// takes the notification for the acceptance it did not get, and each later change reaches the subscriber once
#[gtest]
#[tokio::test]
async fn n_sub_upd_7597_a_replaced_copy_is_relayed_no_more_once_its_replacement_notifies() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    source
        .answer_in_turn(
            || Mock::given(method("POST")).and(path("/s1/ngsi-ld/v1/subscriptions")),
            vec![
                source_answer::status(StatusCode::CREATED),
                source_answer::status(StatusCode::CREATED).set_delay(ANSWERS_AFTER),
            ],
        )
        .await?;
    let deletions = SourceRequest::matching(Method::DELETE, "/s1/ngsi-ld/v1/subscriptions/.+");
    source.answer_when(deletions, source_answer::status(StatusCode::NO_CONTENT)).await?;
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .operations([DistributedOperation::CreateSubscription, DistributedOperation::DeleteSubscription])
        .management(RegistrationManagementInfo::builder().timeout(FORWARDING_TIMEOUT_MS).build()?)
        .build()?;
    broker.registrations().register(&registration).send().await?;
    let _cleanup = Cleanup::of(&broker).registration(&namespace.registration_id(1)?).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let first_copy = placed_copy_id(&source, "s1", &vehicle_type).await?;
    let described = SubscriptionFragment::builder().description("marker-two").build()?;
    broker.subscriptions().update(&subscription_id, &described).send().await?;
    let placed = source.wait_for_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions", 2).await?;
    let [_, replacement] = placed.as_slice() else {
        return fail!("the source is sent two copies, not {}", placed.len());
    };
    let replacement = forwarded_body::subscription(replacement)?.id().clone();

    let vehicle_id = namespace.urn("Vehicle", 1)?;
    for (number, copy_id, status) in [(1, &replacement, StatusCode::OK), (2, &first_copy, StatusCode::NOT_FOUND)] {
        let vehicle = Entity::output_builder()
            .id(vehicle_id.clone())
            .entity_type(vehicle_type.clone())
            .property("speed", 40)
            .build()?;
        let body = notification_body_numbered(&namespace, number, copy_id, vec![vehicle], core_context()?)?;
        expect_that!(&relay(&broker, &APPLICATION_LD_JSON, &body).await?, answered(status));
    }

    let of_vehicle = [BodyPattern::Contains(vehicle_id.to_string())];
    sink.wait_for_at_least_where(1, &of_vehicle, 1).await?;
    verify_that!(sink.received_where(1, &of_vehicle).await?, len(eq(1)))
}
