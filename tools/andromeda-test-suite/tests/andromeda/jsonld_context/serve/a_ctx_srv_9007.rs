//! A hosted context is listed and served after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    hosted_context::HostedContext,
    namespace::Namespace,
    problem::answered,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{headers::Accept, operation::ContextKindFilter},
    model::{Context, ContextEntry, InlineContext},
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, Add @context of an inline context
/// stores it; once the server has ended every session of the tenant's database while they sat idle (at least one), List
/// @contexts of kind Hosted lists one URL; once it has ended them again, Serve @context of the stored identifier
/// answers 200
/// Clause: 5.13.2, 5.13.3, 5.13.4
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_ctx_srv_9007_a_hosted_context_is_listed_and_served_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let hosted = HostedContext::add(
        &tenant,
        &Context::Single(ContextEntry::Inline(
            format!(r#"{{"Spot": "https://test.andromeda/{namespace}/Spot"}}"#).parse::<InlineContext>()?,
        )),
    )
    .await?;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let listed = tenant
        .with_accept(Accept::any())
        .contexts()
        .list()
        .kind(ContextKindFilter::Hosted)
        .send()
        .await?;
    expect_that!(listed, len(eq(1)));
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let served = tenant.with_responses().with_accept(Accept::any()).contexts().serve(&hosted.id).send().await;
    expect_that!(&served, answered(StatusCode::OK));
    Ok(())
}
