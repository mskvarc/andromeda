//! A Subscription reaches another tenant of the broker it came from through a second broker.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    eventually::retried,
    namespace::Namespace,
    notification_sink::NotificationSink,
    outcome::Done,
    peer_role::PeerRole,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, Lossless, NgsiLdMediaType},
    registration::{CSourceRegistration, EntityInfo, OperationGroup, RegistrationInfo},
    subscription::{Endpoint, NotificationParams, Subscription},
};
use std::time::Duration;

/// How long the sink is watched for a second notification of the same change.
const QUIET: Duration = Duration::from_secs(3);

/// Pins: broker B holds a registration of broker A for tenant T, and broker A holds one of broker B in its default
/// tenant, neither with a `contextSourceAlias`. A Subscription created in the default tenant of broker A is notified
/// once of an Entity created in tenant T
/// Clause: 5.8.1.4, 4.3.6.4, 5.12
/// Tenant: private (the Subscription has to reach a second tenant of the broker it is created on)
/// Recorded: "each Tenant found within each registered Context Source shall be considered separately", so the copy at
/// broker B is placed in tenant T although broker A forwarded it, and only the tenant it came from is left out
#[gtest]
#[tokio::test]
async fn n_sub_cre_7660_a_subscription_reaches_another_tenant_of_the_broker_it_came_from() -> Result<()> {
    let namespace = Namespace::fresh();
    let (broker_a, broker_b) = (broker::front()?, broker::client(BrokerRole::B)?);
    let tenant = broker::private_tenant(&broker_a, &namespace).await?;
    let sink = NotificationSink::start().await?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let subscription_id = namespace.subscription_id(1)?;
    let vehicles = RegistrationInfo::builder()
        .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
        .build()?;
    let of_the_tenant = CSourceRegistration::builder(broker::peer(PeerRole::A)?)
        .id(namespace.registration_id(1)?)
        .tenant(namespace.tenant()?)
        .information([vehicles.clone()])
        .operations([OperationGroup::FederationOps])
        .build()?;
    broker_b.registrations().register(&of_the_tenant).send().await?;
    let of_broker_b = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(namespace.registration_id(2)?)
        .information([vehicles])
        .operations([OperationGroup::FederationOps])
        .build()?;
    broker_a.registrations().register(&of_broker_b).send().await?;
    let _cleanup = (
        Cleanup::of(&broker_a)
            .registration(&namespace.registration_id(2)?)
            .subscription(&subscription_id),
        Cleanup::of(&broker_b).registration(&namespace.registration_id(1)?),
    );
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    broker_a.subscriptions().create(&subscription).send().await?;
    retried(async || {
        let copies = tenant.with_accept(Accept::any()).subscriptions().query().send().await?;
        verify_that!(copies.items(), len(eq(1)))
    })
    .await?;

    let vehicle = Entity::builder()
        .id(namespace.urn("Vehicle", 1)?)
        .entity_type(vehicle_type.clone())
        .property("speed", 40)
        .build()?;
    tenant.entities().create(&vehicle).send().await?.done()?;

    let notification = sink.wait_for(1, 1).await?.entities(Lossless::Normalized)?;
    expect_that!(notification.subscription_id(), eq(&subscription_id));
    expect_that!(notification.data(), len(eq(1)));
    verify_that!(sink.count_after(1, QUIET).await?, eq(1))
}
