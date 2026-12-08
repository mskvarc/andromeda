//! A remote context is downloaded, and downloaded again once it lapses, under the broker's one user agent.

use andromeda_test_suite::{
    broker,
    broker_user_agent,
    eventually::retried,
    namespace::Namespace,
    outcome::Done,
    remote_context::{RemoteContexts, ServedAnswer},
};
use googletest::prelude::*;
use http::header::CACHE_CONTROL;
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, Entity, NgsiLdMediaType},
};

/// Pins: Create Entity naming a remote @context in its Link header downloads that @context with exactly one
/// `User-Agent`, `andromeda/` and the release the broker reports, and the download that follows once its `max-age=1`
/// lapsed carries exactly the same one
/// Clause: 6.3.16, 5.13.1
/// Recorded: IETF RFC 9110 section 10.1.5 says a user agent should send a `User-Agent` field; the broker names itself
/// with its release on every request it sends, downloads of an @context included
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9109_a_remote_context_is_downloaded_and_downloaded_again_under_the_brokers_one_user_agent() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let expected = broker_user_agent::expected(&broker).await?;
    let document = "ctx/user-agent.jsonld";
    contexts
        .serve_answer(
            document,
            &format!(
                r#"{{"@context": {{"Building_{namespace}": "https://test.andromeda/{namespace}/Building", "name": "https://test.andromeda/{namespace}/name"}}}}"#
            ),
            ServedAnswer::ok()
                .with_media_type("application/ld+json")
                .with_header(CACHE_CONTROL, "public, max-age=1".parse()?),
        )
        .await?;
    let linked = broker.with_context(Context::Single(contexts.reference(document)?))?;
    let building_id = namespace.urn("Building", 1)?;
    let building = Entity::builder()
        .id(building_id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .property("name", "Eiffel Tower")
        .build()?;
    linked.entities().create(&building).send().await?.done()?;
    expect_that!(contexts.downloads(document).await?, ge(1));
    retried(async || {
        linked
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&building_id)
            .send()
            .await?;
        verify_that!(contexts.downloads(document).await?, ge(2))
    })
    .await?;
    let downloads = contexts.download_headers(document).await?;
    let user_agents: Vec<_> = downloads.iter().map(broker_user_agent::recorded).collect();
    expect_that!(user_agents, each(elements_are![eq(&expected)]));
    Ok(())
}
