//! The copy of a Subscription follows the `localOnly` of the registration it is placed under.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    eventually::retried,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    recording_relay::RecordingRelay,
    source_request::SourceRequest,
    subscribed_peer::COPY_OPERATIONS,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    model::NgsiLdMediaType,
    query::Locality,
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo, RegistrationManagementInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: with broker B registered at broker A and broker C at B, a Subscription at A has a copy at B, which has one at C.
/// Update Context Source Registration of B at A with `localOnly` true makes the copy at B `localOnly` and has the one at
/// C deleted. The same with `localOnly` false takes the member from the copy at B, and C is given a copy again
/// Clause: 5.8.1.4, 5.9.3, 5.5.13, 5.2.34
#[gtest]
#[tokio::test]
async fn n_sub_upd_9018_a_copy_follows_the_local_only_of_its_registration() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let sink = NotificationSink::start().await?;
    let (before_b, before_c) = (RecordingRelay::start(BrokerRole::B)?, RecordingRelay::start(BrokerRole::C)?);
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let (onward_id, registration_id) = (namespace.registration_id(1)?, namespace.registration_id(2)?);
    let subscription_id = namespace.subscription_id(1)?;
    for (client, id, endpoint) in [(&broker_b, &onward_id, before_c.endpoint()), (&broker, &registration_id, before_b.endpoint())] {
        let registration = CSourceRegistration::builder(endpoint.clone())
            .id(id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
                .build()?])
            .mode(RegistrationMode::Inclusive)
            .operations(COPY_OPERATIONS)
            .build()?;
        client.registrations().register(&registration).send().await?;
    }
    let _onward_cleanup = Cleanup::of(&broker_b).registration(&onward_id);
    let _cleanup = Cleanup::of(&broker).registration(&registration_id).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker.subscriptions().create(&subscription).send().await?;
    let placements = SourceRequest::new(Method::POST, "/ngsi-ld/v1/subscriptions");
    let deletions = SourceRequest::matching(Method::DELETE, "/ngsi-ld/v1/subscriptions/.+");
    let copy_id = retried(async || {
        let placed = before_b.received_matching(&placements).await?;
        Ok(forwarded_body::subscription(placed.first().or_fail()?)?.id().clone())
    })
    .await?;

    for (locality, held, placed_at_c, deleted_at_c) in [
        (None, Locality::Unspecified, 1, 0),
        (Some(Locality::Local), Locality::Local, 1, 1),
        (Some(Locality::Distributed), Locality::Unspecified, 2, 1),
    ] {
        if let Some(locality) = locality {
            let scoped = RegistrationFragment::builder()
                .management(RegistrationManagementInfo::builder().locality(locality).build()?)
                .build()?;
            broker.registrations().update(&registration_id, &scoped).send().await?;
        }
        retried(async || {
            let copy = broker_b.subscriptions().retrieve(&copy_id).send().await?;
            verify_that!(copy.locality(), eq(held))?;
            verify_that!(before_c.received_matching(&placements).await?, len(eq(placed_at_c)))?;
            verify_that!(before_c.received_matching(&deletions).await?, len(eq(deleted_at_c)))
        })
        .await?;
    }
    expect_that!(before_b.received_matching(&placements).await?, len(eq(1)));

    // The relays end with the test, before the cleanup, and a deletion sent after that never reaches the copies.
    broker.subscriptions().delete(&subscription_id).send().await?;
    retried(async || verify_that!(before_c.received_matching(&deletions).await?, len(eq(2)))).await
}
