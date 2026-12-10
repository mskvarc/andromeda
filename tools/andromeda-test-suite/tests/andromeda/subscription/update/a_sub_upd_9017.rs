//! A subscription is read and updated after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    identity_matcher::has_id,
    namespace::Namespace,
    notification_sink::NotificationSink,
    problem::answered,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    subscription::{Endpoint, NotificationParams, Subscription, SubscriptionFragment},
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, Create Subscription answers 201;
/// once the server has ended every session of the tenant's database while they sat idle (at least one), Retrieve
/// Subscription answers it with the same id; once it has ended them again, Update Subscription of its `description`
/// answers 204, and Retrieve Subscription answers the new `description`
/// Clause: 5.8.1, 5.8.2, 5.8.3
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first and runs
/// once more on a probed one when the session turns out to have ended, and a transaction begins once more on a probed
/// one when its `BEGIN` finds the session ended
#[gtest]
#[tokio::test]
async fn a_sub_upd_9017_a_subscription_is_read_and_updated_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let sink = NotificationSink::start().await?;
    let subscription_id = namespace.subscription_id(1)?;
    let _subscription_cleanup = Cleanup::of(&tenant).subscription(&subscription_id);
    let subscription = Subscription::builder()
        .id(subscription_id.clone())
        .description("before")
        .entities([namespace.entity_type("Building")?.as_str()])
        .notification(NotificationParams::builder(Endpoint::builder(sink.endpoint(1)?).accept(NgsiLdMediaType::Json).build()?).build()?)
        .build()?;
    let created = tenant.with_responses().subscriptions().create(&subscription).send().await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let retrieved = json.subscriptions().retrieve(&subscription_id).send().await?;
    expect_that!(retrieved, has_id(&subscription_id));
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let fragment = SubscriptionFragment::builder().description("after").build()?;
    let updated = tenant.with_responses().subscriptions().update(&subscription_id, &fragment).send().await;
    expect_that!(&updated, answered(StatusCode::NO_CONTENT));
    let retrieved_2 = json.subscriptions().retrieve(&subscription_id).send().await?;
    expect_that!(retrieved_2.description(), some(eq("after")));
    Ok(())
}
