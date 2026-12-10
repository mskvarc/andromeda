//! An address list set from the environment refuses a redirect to its addresses.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    hosted_context::HostedContext,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    remote_context::{RemoteContexts, ServedAnswer},
};
use googletest::prelude::*;
use http::{StatusCode, header::LOCATION};
use ngsi_ld::model::{Context, ContextEntry, Entity, ErrorType, InlineContext, Input};

/// Serve, at `path` on the test's server, a 302 to the `localhost` URL of a @context stored on `client`.
async fn serve_loopback_redirect(client: &BrokerClient, contexts: &RemoteContexts, namespace: &Namespace, path: &str) -> Result<()> {
    let stored = HostedContext::add(
        client,
        &Context::Single(ContextEntry::Inline(
            format!(r#"{{"speed": "https://test.andromeda/{namespace}/speed"}}"#).parse::<InlineContext>()?,
        )),
    )
    .await?;
    let mut loopback = stored.url;
    loopback.set_host(Some("localhost"))?;
    contexts
        .serve_answer(
            path,
            "",
            ServedAnswer::ok()
                .with_status(StatusCode::FOUND)
                .with_header(LOCATION, loopback.as_str().parse()?),
        )
        .await?;
    Ok(())
}

fn device(namespace: &Namespace, number: u32) -> Result<Entity<Input>> {
    Ok(Entity::builder()
        .id(namespace.urn("Device", number)?)
        .entity_type(namespace.entity_type("Device")?)
        .property("speed", 3)
        .build()?)
}

/// Pins: On a broker whose environment sets `jsonld.fetch.denied_addresses` to `127.0.0.0/8,::1`, Create Entity
/// under a Link header naming a URL on the test's server that answers 302 to a `localhost` URL of a @context the
/// broker stores answers 504 `LdContextNotAvailable`, and the test's server answers that one download; on a broker
/// with no address list the same create answers 201
/// Clause: 5.5.6, 6.3.2, 6.3.5
/// Recorded: Andromeda configuration, not v1.9.1: an environment variable sets an address list by its members
/// separated by commas, and every redirect target of a download is held to the list as its first URL is
#[gtest]
#[tokio::test]
async fn a_ctx_exp_9038_an_address_list_set_from_the_environment_refuses_a_redirect_to_its_addresses() -> Result<()> {
    let namespace = Namespace::fresh();
    let contexts = RemoteContexts::start().await?;
    let front = broker::client(BrokerRole::Front)?;
    let denied = "jc/loopback-denied/redirect.jsonld";
    serve_loopback_redirect(&front, &contexts, &namespace, denied).await?;
    let refused = front
        .with_context(Context::Single(contexts.reference(denied)?))?
        .with_responses()
        .entities()
        .create(&device(&namespace, 1)?)
        .send()
        .await;
    expect_that!(&refused, problem(StatusCode::GATEWAY_TIMEOUT, ErrorType::LdContextNotAvailable));
    expect_that!(contexts.downloads(denied).await?, eq(1));
    // The broker serves a stored context on its own loopback address as well, so without an address list the
    // download follows the redirect and the create lands.
    let open = broker::client(BrokerRole::Conformance)?;
    let allowed = "jc/loopback-allowed/redirect.jsonld";
    serve_loopback_redirect(&open, &contexts, &namespace, allowed).await?;
    open.with_context(Context::Single(contexts.reference(allowed)?))?
        .entities()
        .create(&device(&namespace, 2)?)
        .send()
        .await?
        .done()?;
    Ok(())
}
