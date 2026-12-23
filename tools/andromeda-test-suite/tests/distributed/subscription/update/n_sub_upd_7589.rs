//! A source that deletes no copy is given one, however often its subscription is updated.

use andromeda_test_suite::{
    body_pattern::BodyPattern,
    broker,
    cleanup::Cleanup,
    context_source::ContextSource,
    core_context::core_context,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    relayed_copy::{accept_copies, notification_body, placed_copy_id, relay},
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

/// Pins: Three Update Subscriptions raising the q of a Subscription to speed>50, over an inclusive registration that
/// offers `createSubscription` alone, send its source nothing after the copy it was given; a notification of that copy
/// holding a Vehicle of speed 20 and one of speed 60 is relayed with the one of speed 60
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.6
/// Recorded: a copy in place of the first would be one more at the source with every update, since the source deletes
/// none, so Andromeda leaves it the first and decides the q on what it notifies
#[gtest]
#[tokio::test]
async fn n_sub_upd_7589_a_source_that_deletes_no_copy_is_given_no_further_one() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    accept_copies(&source, "s1").await?;
    let registration = CSourceRegistration::builder(source.endpoint("s1")?)
        .id(namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::CreateSubscription])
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
    let copy_id = placed_copy_id(&source, "s1", &vehicle_type).await?;
    for speed in [30, 40, 50] {
        let fragment = SubscriptionFragment::builder().q(q::attr("speed").gt(speed).build()?).build()?;
        broker.subscriptions().update(&subscription_id, &fragment).send().await?;
    }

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
    let answer = relay(&broker, &APPLICATION_LD_JSON, &notification_body(&namespace, &copy_id, data, core_context()?)?).await?;
    expect_that!(&answer, answered(StatusCode::OK));
    let relayed = sink.wait_for_at_least_where(1, &[BodyPattern::Contains(fast.to_string())], 1).await?;
    expect_that!(relayed, len(eq(1)));
    expect_that!(sink.received_where(1, &[BodyPattern::Contains(slow.to_string())]).await?, is_empty());
    expect_that!(source.received_on(Method::POST, "/s1/ngsi-ld/v1/subscriptions").await?, len(eq(1)));
    expect_that!(
        source
            .received_matching(&SourceRequest::any_matching("/s1/ngsi-ld/v1/subscriptions/.+"))
            .await?,
        is_empty()
    );
    Ok(())
}
