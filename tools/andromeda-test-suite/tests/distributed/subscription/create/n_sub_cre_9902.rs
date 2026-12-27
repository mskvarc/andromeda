//! A Subscription under a registration with `localOnly` is held by its source and goes no further.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    eventually::retried,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    problem::answered,
    recording_relay::RecordingRelay,
    source_request::SourceRequest,
    subscribed_peer::COPY_OPERATIONS,
};
use googletest::prelude::*;
use http::{Method, StatusCode};
use ngsi_ld::{
    model::{Entity, EntityFragment, Lossless, NgsiLdMediaType},
    query::{Locality, q},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo, RegistrationManagementInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: with broker B registered at broker A with `localOnly` true and broker C registered at B, Create Subscription at A
/// places one copy with `localOnly` true at B and none at C, and a change of a Vehicle at B notifies the subscriber.
/// Update Subscription with a `q` reaches the copy, and Delete Subscription deletes it. No request for the copy has a
/// query string
/// Clause: 5.8.1.4, 5.8.2.4, 5.8.5.4, 5.5.13, 5.2.34, 6.3.18
/// Recorded: clause 5.5.13 asks for a local scope at the source, and 6.3.18 defines the `local` parameter for no
/// Subscription resource, so the scope travels as the `localOnly` of the copy
#[gtest]
#[tokio::test]
async fn n_sub_cre_9902_a_subscription_goes_no_further_than_a_source_registered_as_local_only() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let (before_b, before_c) = (RecordingRelay::start(BrokerRole::B)?, RecordingRelay::start(BrokerRole::C)?);
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 10)
        .build()?;
    broker_b.entities().create(&vehicle).locality(Locality::Local).send().await?.done()?;
    let information = RegistrationInfo::builder()
        .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
        .build()?;
    let onward = CSourceRegistration::builder(before_c.endpoint().clone())
        .id(namespace.registration_id(1)?)
        .information([information.clone()])
        .mode(RegistrationMode::Inclusive)
        .operations(COPY_OPERATIONS)
        .build()?;
    broker_b.registrations().register(&onward).send().await?;
    let _onward_cleanup = Cleanup::of(&broker_b).registration_of(&onward);
    let local_only = CSourceRegistration::builder(before_b.endpoint().clone())
        .id(namespace.registration_id(2)?)
        .information([information])
        .mode(RegistrationMode::Inclusive)
        .operations(COPY_OPERATIONS)
        .management(RegistrationManagementInfo::builder().locality(Locality::Local).build()?)
        .build()?;
    broker.registrations().register(&local_only).send().await?;
    let _cleanup = Cleanup::of(&broker).registration_of(&local_only).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;

    broker.subscriptions().create(&subscription).send().await?;
    let placements = SourceRequest::new(Method::POST, "/ngsi-ld/v1/subscriptions");
    let copy = retried(async || {
        let placed = before_b.received_matching(&placements).await?;
        verify_that!(placed, len(eq(1)))?;
        let copy = forwarded_body::subscription(placed.first().or_fail()?)?;
        let held = broker_b.subscriptions().retrieve(copy.id()).send().await?;
        verify_that!(held.locality(), eq(Locality::Local))?;
        Ok(copy)
    })
    .await?;
    expect_that!(copy.locality(), eq(Locality::Local));
    let faster = |speed: i32| EntityFragment::builder().property("speed", speed).build();
    broker_b
        .entities()
        .merge(&vehicle_id, &faster(20)?)
        .locality(Locality::Local)
        .send()
        .await?
        .done()?;
    let notified = sink.wait_for(1, 1).await?.entities(Lossless::Normalized)?;
    expect_that!(notified.data().as_slice(), elements_are![has_attribute("speed", any_attribute().value(20))]);

    let speeding = SubscriptionFragment::builder().q(q::attr("speed").gt(50).build()?).build()?;
    broker.subscriptions().update(&subscription_id, &speeding).send().await?;
    let updates = SourceRequest::matching(Method::PATCH, "/ngsi-ld/v1/subscriptions/.+");
    retried(async || verify_that!(before_b.received_matching(&updates).await?, len(eq(1)))).await?;
    for speed in [30, 60] {
        broker_b
            .entities()
            .merge(&vehicle_id, &faster(speed)?)
            .locality(Locality::Local)
            .send()
            .await?
            .done()?;
    }
    let notified = sink.wait_for(1, 2).await?.entities(Lossless::Normalized)?;
    expect_that!(notified.data().as_slice(), elements_are![has_attribute("speed", any_attribute().value(60))]);

    broker.subscriptions().delete(&subscription_id).send().await?;
    retried(async || {
        let gone = broker_b.with_responses().subscriptions().retrieve(copy.id()).send().await;
        verify_that!(&gone, answered(StatusCode::NOT_FOUND))
    })
    .await?;

    let queries: Vec<_> = before_b
        .journal()
        .await
        .iter()
        .filter(|request| request.url.path().starts_with("/ngsi-ld/v1/subscriptions"))
        .map(|request| request.url.query().map(ToOwned::to_owned))
        .collect();
    expect_that!(queries, each(none()));
    verify_that!(before_c.received_matching(&placements).await?, len(eq(0)))
}
