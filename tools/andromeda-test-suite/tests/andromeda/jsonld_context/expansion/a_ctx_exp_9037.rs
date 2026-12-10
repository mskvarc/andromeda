//! A redirect to a refused host name is refused past a proxy variable.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    hosted_context::HostedContext,
    namespace::Namespace,
    problem::problem,
    remote_context::{RemoteContexts, ServedAnswer},
};
use googletest::prelude::*;
use http::{StatusCode, header::LOCATION};
use ngsi_ld::model::{Context, ContextEntry, Entity, ErrorType, InlineContext};

/// Pins: On a broker whose environment names an HTTP proxy that refuses every connection and whose `@context`
/// downloads refuse loopback addresses, Create Entity under a Link header naming a URL on the test's server that
/// answers 302 to a `localhost` URL answers 504 `LdContextNotAvailable`, and the test's server answers that one
/// download
/// Clause: 5.5.6, 6.3.2, 6.3.5
/// Recorded: Andromeda configuration, not v1.9.1: every redirect target of a download is held to the address policy
/// as its first URL is, its host name resolved by the broker over a direct connection whatever proxy the environment
/// names
#[gtest]
#[tokio::test]
async fn a_ctx_exp_9037_a_redirect_to_a_refused_host_name_is_refused_past_a_proxy_variable() -> Result<()> {
    let namespace = Namespace::fresh();
    let proxied = broker::client(BrokerRole::Proxied)?;
    let contexts = RemoteContexts::start().await?;
    let stored = HostedContext::add(
        &proxied,
        &Context::Single(ContextEntry::Inline(
            format!(r#"{{"speed": "https://test.andromeda/{namespace}/speed"}}"#).parse::<InlineContext>()?,
        )),
    )
    .await?;
    // The broker serves the stored context on its own loopback address as well, so the download would read the
    // redirect target and the create would answer 201 unless the address policy refuses the hop.
    let mut loopback = stored.url;
    loopback.set_host(Some("localhost"))?;
    let path = "jc/past-proxy/redirect.jsonld";
    contexts
        .serve_answer(
            path,
            "",
            ServedAnswer::ok()
                .with_status(StatusCode::FOUND)
                .with_header(LOCATION, loopback.as_str().parse()?),
        )
        .await?;
    let device = Entity::builder()
        .id(namespace.urn("Device", 1)?)
        .entity_type(namespace.entity_type("Device")?)
        .property("speed", 3)
        .build()?;
    let created = proxied
        .with_context(Context::Single(contexts.reference(path)?))?
        .with_responses()
        .entities()
        .create(&device)
        .send()
        .await;
    expect_that!(&created, problem(StatusCode::GATEWAY_TIMEOUT, ErrorType::LdContextNotAvailable));
    expect_that!(contexts.downloads(path).await?, eq(1));
    Ok(())
}
