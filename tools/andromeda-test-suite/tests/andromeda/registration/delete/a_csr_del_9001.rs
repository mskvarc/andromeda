//! A deletion sent while an update of the registration's endpoint is uncommitted notifies the endpoint the update wrote.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    config::SuiteConfig,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::no_content,
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use ngsi_ld::{
    model::{NgsiLdMediaType, Output},
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo, TriggerReason},
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: in a private tenant, an Update Context Source Registration writing `endpoint` and a Delete Context Source
/// Registration of the same registration, the deletion sent while the update's write is uncommitted, are both answered
/// 204, and the Context Source Registration Subscription watching the registration is notified of the deletion
/// (`noLongerMatching`) with the `endpoint` the update wrote
/// Clause: 5.9.4.4, 5.11.7, 5.3.3
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_del_9001_a_deletion_sent_while_an_update_of_the_endpoint_is_uncommitted_notifies_the_endpoint_written() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let sink = NotificationSink::start().await?;
    let origin = SuiteConfig::get()?.unreachable_origin();
    let moved = origin.join("moved")?;
    let registration_id = namespace.registration_id(1)?;
    let subscription_id = namespace.subscription_id(1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let _cleanup = Cleanup::of(&tenant).registration(&registration_id).registration_subscription(&subscription_id);
    let registration = CSourceRegistration::builder(origin.as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
        .build()?;
    tenant.registrations().register(&registration).send().await?;
    let subscription = Subscription::registration_builder()
        .id(subscription_id.clone())
        .entities([vehicle_type.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    tenant.registration_subscriptions().create(&subscription).send().await?;
    sink.wait_for_at_least(1, 1).await?;
    let moving = RegistrationFragment::builder().endpoint(moved.as_str()).build()?;
    let writer = tenant.with_responses();
    let (updated, deleted) = sent_while_uncommitted(
        &database,
        async { writer.registrations().update(&registration_id, &moving).send().await },
        async { writer.registrations().delete(&registration_id).send().await },
    )
    .await?;
    expect_that!(&updated, no_content());
    expect_that!(&deleted, no_content());
    sink.wait_for_at_least(1, 3).await?;
    let mut deletions = Vec::new();
    for received in sink.received(1).await? {
        let notification = received.registrations()?;
        if notification.trigger_reason() == TriggerReason::NoLongerMatching {
            deletions.push(notification);
        }
    }
    expect_that!(deletions, len(eq(1)));
    let deletion = deletions.first().or_fail()?;
    verify_that!(deletion.data().first().map(CSourceRegistration::<Output>::endpoint), some(eq(&moved)))
}
