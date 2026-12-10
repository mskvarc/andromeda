//! A download held to a refusing address policy connects directly past a proxy variable.

use andromeda_test_suite::{broker, broker_role::BrokerRole, namespace::Namespace, outcome::Done, remote_context::RemoteContexts};
use googletest::prelude::*;
use ngsi_ld::model::{Context, Entity};

/// Pins: On a broker whose environment names an HTTP proxy that refuses every connection and whose `@context`
/// downloads refuse loopback addresses, Create Entity under a Link header naming a `@context` the test serves answers
/// 201, and the test's server answers that one download
/// Clause: 6.3.5
/// Recorded: Andromeda configuration, not v1.9.1: a download held to an address policy that refuses any address
/// connects to the address the broker resolved and goes through no proxy, since a proxy resolves the host itself where
/// the policy cannot judge the address
#[gtest]
#[tokio::test]
async fn a_ctx_exp_9036_a_download_under_a_refusing_address_policy_connects_directly_past_a_proxy_variable() -> Result<()> {
    let namespace = Namespace::fresh();
    let proxied = broker::client(BrokerRole::Proxied)?;
    let contexts = RemoteContexts::start().await?;
    let path = "jc/past-proxy/direct.jsonld";
    contexts
        .serve(
            path,
            &format!(r#"{{"@context": {{"speed": "https://test.andromeda/{namespace}/speed"}}}}"#),
            Some("application/ld+json"),
        )
        .await?;
    let device = Entity::builder()
        .id(namespace.urn("Device", 1)?)
        .entity_type(namespace.entity_type("Device")?)
        .property("speed", 3)
        .build()?;
    proxied
        .with_context(Context::Single(contexts.reference(path)?))?
        .entities()
        .create(&device)
        .send()
        .await?
        .done()?;
    expect_that!(contexts.downloads(path).await?, eq(1));
    Ok(())
}
