//! A copy whose registration withdraws the Subscription operations is left alone and still relayed.

use andromeda_test_suite::{
    body_json::json_contains_text,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{placed_copy_id, register_copy_source, relay_vehicle},
    source_request::SourceRequest,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{Lossless, NgsiLdMediaType},
    query::q,
    registration::{OperationGroup, RegistrationFragment},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Update Context Source Registration from `federationOps` to `retrieveOps`, over a Subscription forwarded to its
/// source; what the source notifies under its copy is answered 200 and relayed. An Update Subscription with a `q` is
/// not sent to the source, and what the copy notifies is judged by that `q`. Once the registration offers
/// `federationOps` again, the copy is sent one update that holds the `q`. With `retrieveOps` once more, Delete
/// Subscription is not sent to the source, and what the copy notifies is answered 404
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.5.4, 5.8.6, 4.3.6.1
/// Recorded: clause 5.8.1.4 has a deletion sent when the registration matches no longer, and only where it indicates
/// support for the operation, so a source that offers it no longer keeps its copy
#[gtest]
#[tokio::test]
async fn n_sub_upd_7665_a_copy_whose_registration_withdraws_the_subscription_operations_is_left_and_relayed() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (registration_id, subscription_id) = (namespace.registration_id(1)?, namespace.subscription_id(1)?);
    let updates = SourceRequest::matching(Method::PATCH, "/s1/ngsi-ld/v1/subscriptions/.+");
    let deletions = SourceRequest::matching(Method::DELETE, "/s1/ngsi-ld/v1/subscriptions/.+");
    let withdrawn = RegistrationFragment::builder().operations([OperationGroup::RetrieveOps]).build()?;
    let offered = RegistrationFragment::builder().operations([OperationGroup::FederationOps]).build()?;
    register_copy_source(&broker, &source, &namespace, "s1").await?;
    let _cleanup = Cleanup::of(&broker).registration(&registration_id).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;

    // A copy the broker has no answer for yet is withdrawn with the operations.
    expect_that!(&relay_vehicle(&broker, &namespace, &copy_id, 1, 40).await?, answered(StatusCode::OK));

    broker.registrations().update(&registration_id, &withdrawn).send().await?;
    expect_that!(&relay_vehicle(&broker, &namespace, &copy_id, 2, 40).await?, answered(StatusCode::OK));
    sink.wait_for_at_least(1, 2).await?;

    let faster = SubscriptionFragment::builder().q(q::attr("speed").gt(50).build()?).build()?;
    broker.subscriptions().update(&subscription_id, &faster).send().await?;
    expect_that!(&relay_vehicle(&broker, &namespace, &copy_id, 3, 40).await?, answered(StatusCode::OK));
    expect_that!(&relay_vehicle(&broker, &namespace, &copy_id, 4, 60).await?, answered(StatusCode::OK));
    let relayed = sink.wait_for_at_least(1, 3).await?;
    let vehicles = relayed
        .iter()
        .map(|notification| Ok(notification.entities(Lossless::Normalized)?.data().clone()))
        .collect::<Result<Vec<_>>>()?
        .concat();
    expect_that!(
        vehicles,
        elements_are![
            has_id(&namespace.urn("Vehicle", 1)?),
            has_id(&namespace.urn("Vehicle", 2)?),
            has_id(&namespace.urn("Vehicle", 4)?)
        ]
    );
    expect_that!(source.received_matching(&updates).await?, len(eq(0)));

    broker.registrations().update(&registration_id, &offered).send().await?;
    let sent = source.wait_for_matching(&updates, 1).await?;
    expect_that!(sent.first().or_fail()?.body.as_slice(), json_contains_text("$.q", ">50"));

    broker.registrations().update(&registration_id, &withdrawn).send().await?;
    broker.subscriptions().delete(&subscription_id).send().await?;
    expect_that!(&relay_vehicle(&broker, &namespace, &copy_id, 5, 60).await?, answered(StatusCode::NOT_FOUND));
    expect_that!(source.received_matching(&updates).await?, len(eq(1)));
    expect_that!(source.received_matching(&deletions).await?, len(eq(0)));
    verify_that!(sink.received(1).await?, len(eq(3)))
}
