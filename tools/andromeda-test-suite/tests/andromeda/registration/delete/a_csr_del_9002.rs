//! A deletion sent while an update of the registration's endpoint is uncommitted leaves no subscription copy at either
//! endpoint.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    context_source::ContextSource,
    forwarded_body,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::no_content,
    relayed_copy::{accept_copies, placed_copy_id},
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::Method;
use ngsi_ld::{
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationFragment, RegistrationInfo, RegistrationMode},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: in a private tenant, a registration advertising `createSubscription` and `deleteSubscription`, through which
/// the reduced copy of a subscription was placed at its source below the prefix `a`, is updated to the endpoint below
/// the prefix `b` and deleted, the deletion sent while the update's write is uncommitted. Both are answered 204, and
/// the source receives a DELETE of the copy below `a`, where it holds it, and of each copy it was sent below `b`
/// Clause: 5.9.4.4, 5.8.1.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_del_9002_a_deletion_sent_while_an_update_of_the_endpoint_is_uncommitted_leaves_no_copy_at_either() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let sink = NotificationSink::start().await?;
    let source = ContextSource::start().await?;
    accept_copies(&source, "a").await?;
    accept_copies(&source, "b").await?;
    let registration_id = namespace.registration_id(1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let _cleanup = Cleanup::of(&tenant).registration(&registration_id).subscription(&subscription_id);
    let registration = CSourceRegistration::builder(source.endpoint("a")?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(vehicle_type.clone()).with_id_pattern(namespace.id_pattern("Vehicle")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::CreateSubscription, DistributedOperation::DeleteSubscription])
        .build()?;
    tenant.registrations().register(&registration).send().await?;
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint("sink")?).build()?).build()?)
        .build()?;
    tenant.subscriptions().create(&subscription).send().await?;
    let copy_id = placed_copy_id(&source, "a", &vehicle_type).await?;
    let moving = RegistrationFragment::builder().endpoint(source.endpoint("b")?.as_str()).build()?;
    let writer = tenant.with_responses();
    let (updated, deleted) = sent_while_uncommitted(
        &database,
        async { writer.registrations().update(&registration_id, &moving).send().await },
        async { writer.registrations().delete(&registration_id).send().await },
    )
    .await?;
    expect_that!(&updated, no_content());
    expect_that!(&deleted, no_content());
    let deleted_below_a = source.wait_for_on(Method::DELETE, &format!("/a/ngsi-ld/v1/subscriptions/{copy_id}"), 1).await?;
    expect_that!(deleted_below_a, len(ge(1)));
    for placed in source.received_on(Method::POST, "/b/ngsi-ld/v1/subscriptions").await? {
        let copy = forwarded_body::subscription(&placed)?;
        let deleted = source
            .wait_for_on(Method::DELETE, &format!("/b/ngsi-ld/v1/subscriptions/{}", copy.id()), 1)
            .await?;
        expect_that!(deleted, len(ge(1)));
    }
    Ok(())
}
