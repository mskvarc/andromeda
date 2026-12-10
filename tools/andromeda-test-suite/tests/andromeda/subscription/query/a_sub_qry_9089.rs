//! Query Subscriptions lists the tenant's subscriptions after the server ended every idle session of the tenant's
//! database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    config::SuiteConfig,
    identity_matcher::ids_in_order,
    namespace::Namespace,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    subscription::{Endpoint, NotificationParams, Subscription},
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding two Subscriptions, once the
/// server has ended every session of the tenant's database while they sat idle (at least one), Query Subscriptions
/// answers both in identifier order
/// Clause: 5.8.4
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_sub_qry_9089_query_subscriptions_lists_them_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let config = SuiteConfig::get()?;
    let building_type = namespace.entity_type("Building")?;
    let ids = [namespace.subscription_id("0000")?, namespace.subscription_id("0001")?];
    let _subscription_cleanup = Cleanup::of(&tenant).subscription(&ids[0]).subscription(&ids[1]);
    for id in &ids {
        let subscription = Subscription::builder()
            .id(id.clone())
            .entities([building_type.as_str()])
            .notification(
                NotificationParams::builder(
                    Endpoint::builder(config.unreachable_origin().join("notify")?.as_str())
                        .accept(NgsiLdMediaType::Json)
                        .build()?,
                )
                .build()?,
            )
            .build()?;
        tenant.subscriptions().create(&subscription).send().await?;
    }
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    expect_that!(ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?, gt(0));
    let listed = tenant.with_accept(Accept::new(NgsiLdMediaType::Json)).subscriptions().query().send().await?;
    expect_that!(listed.items(), ids_in_order(&ids));
    Ok(())
}
