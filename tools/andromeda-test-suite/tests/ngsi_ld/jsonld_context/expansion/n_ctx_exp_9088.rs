//! A scoped context reached through a relative reference is refused like one named directly.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker::{self, BrokerClient},
    entity_matcher::has_attribute,
    hosted_context::HostedContext,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
};
use googletest::prelude::*;
use http::StatusCode;
use iri_rs::IriRefBuf;
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext, NgsiLdMediaType},
};

/// Stores the terms `document` defines as an @context of the broker.
async fn stored(broker: &BrokerClient, document: &str) -> Result<HostedContext> {
    Ok(HostedContext::add(broker, &Context::Single(ContextEntry::Inline(document.parse::<InlineContext>()?))).await?)
}

/// Stores an @context that is the reference `reference` to another @context.
async fn stored_reference(broker: &BrokerClient, reference: String) -> Result<HostedContext> {
    Ok(HostedContext::add(broker, &Context::Single(ContextEntry::Reference(IriRefBuf::new(reference)?))).await?)
}

/// Pins: Create Entity under a Link header naming a stored @context whose `@context` is a reference, relative to its own
/// URL, to a stored @context defining a term with a scoped `@context` answers 400 `BadRequestData`, as it does under a
/// Link header naming the scoped one directly, while the same relative reference to a stored @context without a scoped
/// definition answers 201 and Retrieve Entity under it answers the Attribute under the term that context defines
/// Clause: 5.5.7, 5.13.2.4, JSON-LD 1.1 API section 4.1.2
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9088_a_scoped_context_reached_through_a_relative_reference_is_refused_like_one_named_directly() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let device_type = namespace.entity_type("Device")?;
    let gear = namespace.expanded_term("gear")?;
    let scoped = stored(&broker, &format!(r#"{{"gear": {{"@id": "{gear}", "@context": {{}}}}}}"#)).await?;
    let plain = stored(&broker, &format!(r#"{{"gear": "{gear}"}}"#)).await?;
    let through_scoped = stored_reference(&broker, format!("./{}", scoped.id)).await?;
    let through_plain = stored_reference(&broker, format!("./{}", plain.id)).await?;
    let device = Entity::builder()
        .id(namespace.urn("Device", 1)?)
        .entity_type(device_type)
        .property("speed", 1)
        .build()?;
    let directly = broker
        .with_context(Context::Single(scoped.entry()?))?
        .with_responses()
        .entities()
        .create(&device)
        .send()
        .await;
    expect_that!(&directly, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let relatively = broker
        .with_context(Context::Single(through_scoped.entry()?))?
        .with_responses()
        .entities()
        .create(&device)
        .send()
        .await;
    expect_that!(&relatively, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let geared_id = namespace.urn("Device", 2)?;
    let geared = Entity::builder()
        .id(geared_id.clone())
        .entity_type(namespace.entity_type("Device")?)
        .property("gear", 3)
        .build()?;
    let by_plain = broker.with_context(Context::Single(through_plain.entry()?))?;
    by_plain.entities().create(&geared).send().await?.done()?;
    let retrieved = by_plain
        .with_responses()
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&geared_id)
        .send()
        .await?;
    expect_that!(retrieved.outcome.body(), has_attribute("gear", property().value(3)));
    Ok(())
}
