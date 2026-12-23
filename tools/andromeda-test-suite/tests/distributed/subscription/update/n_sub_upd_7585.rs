//! A copy whose source refuses an update, or takes none, is placed again with the filter the subscriber holds.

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
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: Update Subscription replacing q speed>10 with speed>50 answers 204 and, at a source that answers the update of
/// its copy 400 and at one whose registration does not offer `updateSubscription`, deletes the copy and places one with
/// the q speed>50 under another id
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.6
/// Recorded: the source decides the q its copy carries (5.8.6) and clause 5.8.1.4 does not say what follows from an
/// update it does not take, so Andromeda replaces the copy and the subscriber is notified by the q it holds
#[gtest]
#[tokio::test]
async fn n_sub_upd_7585_a_copy_whose_source_takes_no_update_is_placed_again_with_the_new_q() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    let _cleanup = Cleanup::of(&broker)
        .registration(&namespace.registration_id("refusing")?)
        .registration(&namespace.registration_id("offering-none")?)
        .subscription(&subscription_id);
    let placing = [DistributedOperation::CreateSubscription, DistributedOperation::DeleteSubscription];
    for (prefix, operations) in [
        ("refusing", vec![placing[0], placing[1], DistributedOperation::UpdateSubscription]),
        ("offering-none", placing.to_vec()),
    ] {
        source
            .answer(
                Method::POST,
                &format!("/{prefix}/ngsi-ld/v1/subscriptions"),
                source_answer::status(StatusCode::CREATED),
            )
            .await?;
        for (verb, answer) in [(Method::DELETE, StatusCode::NO_CONTENT), (Method::PATCH, StatusCode::BAD_REQUEST)] {
            source
                .answer_when(
                    SourceRequest::matching(verb, &format!("/{prefix}/ngsi-ld/v1/subscriptions/.+")),
                    source_answer::status(answer),
                )
                .await?;
        }
        let registration = CSourceRegistration::builder(source.endpoint(prefix)?)
            .id(namespace.registration_id(prefix)?)
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations(operations)
            .build()?;
        broker.registrations().register(&registration).send().await?;
    }
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .q(q::attr("speed").gt(10))
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let refusing_copy = placed_copy_id(&source, "refusing", &vehicle_type).await?;
    let offering_none_copy = placed_copy_id(&source, "offering-none", &vehicle_type).await?;
    let fragment = SubscriptionFragment::builder().q(q::attr("speed").gt(50).build()?).build()?;
    broker.subscriptions().update(&subscription_id, &fragment).send().await?;

    for (prefix, first) in [("refusing", refusing_copy), ("offering-none", offering_none_copy)] {
        let withdrawn = source
            .wait_for_on(Method::DELETE, &format!("/{prefix}/ngsi-ld/v1/subscriptions/{first}"), 1)
            .await?;
        expect_that!(withdrawn, len(eq(1)), "{prefix}");
        let placed = source.wait_for_on(Method::POST, &format!("/{prefix}/ngsi-ld/v1/subscriptions"), 2).await?;
        expect_that!(placed, len(eq(2)), "{prefix}");
        let again = forwarded_body::subscription(placed.last().or_fail()?)?;
        expect_that!(again.id(), not(eq(&first)), "{prefix}");
        expect_that!(again.q().map(ToString::to_string), some(contains_substring(">50")), "{prefix}");
    }
    expect_that!(
        source
            .received_matching(&SourceRequest::matching(Method::PATCH, "/offering-none/ngsi-ld/v1/subscriptions/.+"))
            .await?,
        is_empty()
    );
    Ok(())
}
