//! A prefix in a referenced context shortens no identifier.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    broker::{self, BrokerClient},
    core_context::core_entry,
    hosted_context::HostedContext,
    identifier_prefix::{prefix_definition, prefix_document},
    namespace::Namespace,
    outcome::Done,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept, operation::QueryMethod},
    model::{Context, ContextEntry, NgsiLdMediaType},
};

/// The media types the answers are asked in.
const ACCEPTED: [NgsiLdMediaType; 2] = [NgsiLdMediaType::Json, NgsiLdMediaType::JsonLd];

/// Retrieve Entity of the shared entity through `client`, answered as `accept` states, with every identifier required
/// as stored.
async fn expect_retrieved(ids: &BaseIdentifiers, client: &BrokerClient, accept: NgsiLdMediaType, label: &str) -> Result<()> {
    let label = format!("{label}, Retrieve Entity as {}", accept.media_type());
    let received = client
        .with_responses()
        .with_accept(Accept::new(accept))
        .entities()
        .retrieve(&ids.e1)
        .send()
        .await?;
    ids.expect_entity(received.outcome.body(), &label);
    ids.expect_normalized(&received.body, "$", &label);
    Ok(())
}

/// Query Entities of the shared entity's type through `client`, by `method` and answered as `accept` states, with every
/// identifier required as stored.
async fn expect_queried(ids: &BaseIdentifiers, client: &BrokerClient, method: QueryMethod, accept: NgsiLdMediaType, label: &str) -> Result<()> {
    let label = format!("{label}, Query Entities by {method:?} as {}", accept.media_type());
    let received = client
        .with_responses()
        .with_accept(Accept::new(accept))
        .entities()
        .query()
        .method(method)
        .entity_type(&ids.entity_type)
        .send()
        .await?;
    ids.expect_entities(&received, &label);
    Ok(())
}

/// Pins: Retrieve Entity and Query Entities by GET, and Query Entities by POST, under a @context that defines the
/// prefix `ex` for the base of every identifier and is referenced, by a Link header to a served document, by its URL in
/// an `application/ld+json` body beside the core @context, or by a Link header to the URL of a stored @context, answer
/// 200 with `id`, `object`, `datasetId` and the `objectList` entries as the stored URIs byte for byte, as
/// `application/json` and as `application/ld+json`
/// Clause: 5.2.4, 5.2.6, 5.2.37, 5.5.6, 5.5.7, 6.3.5
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9029_a_prefix_in_a_referenced_context_shortens_no_identifier() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    broker.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    contexts
        .serve("ctx/prefix.jsonld", &prefix_document(ids.base()), Some("application/ld+json"))
        .await?;
    let linked = broker.with_context(Context::Single(contexts.reference("ctx/prefix.jsonld")?))?;
    let by_url = broker
        .with_context(Context::Multiple(vec![contexts.reference("ctx/prefix.jsonld")?, core_entry()?]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let stored = HostedContext::add(&broker, &Context::Single(ContextEntry::Inline(prefix_definition(ids.base())?))).await?;
    let by_stored = broker.with_context(Context::Single(stored.entry()?))?;
    for accept in ACCEPTED {
        expect_retrieved(&ids, &linked, accept, "C-link").await?;
        expect_queried(&ids, &linked, QueryMethod::Get, accept, "C-link").await?;
        expect_queried(&ids, &by_stored, QueryMethod::Get, accept, "C-stored").await?;
    }
    expect_queried(&ids, &linked, QueryMethod::Post, NgsiLdMediaType::Json, "C-link").await?;
    expect_queried(&ids, &by_url, QueryMethod::Post, NgsiLdMediaType::Json, "C-url").await?;
    Ok(())
}
