//! A body base that is null or relative is admitted and changes nothing.

use andromeda_test_suite::{
    base_identifiers::{BaseIdentifiers, base_definition, base_document, based_context},
    body_json::json_equals,
    broker,
    core_context::core_entry,
    hosted_context::HostedContext,
    namespace::Namespace,
    outcome::Done,
    problem::problem,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{ContextDelivery, headers::Accept},
    model::{Context, ContextEntry, ErrorType, InlineContext, NgsiLdMediaType},
};

/// The detail of the refusal of a body `@base` that is `true`, which is neither an IRI reference nor `null`.
const NOT_AN_IRI_REFERENCE_DETAIL: &str = "the @context has a member @base that is a boolean, but a string is expected";

/// Pins: Create Entity with absolute identifiers answers 201 under a body @context whose `@base` is `null`, under one
/// whose `@base` is the relative reference `things/`, under a Link header naming a served document that sets that
/// `@base`, and under a Link header naming a stored @context that sets it, and Retrieve Entity under the core @context
/// answers each Entity with its identifiers as written, while Create Entity with a relative `id` under the relative
/// `@base` answers 400 `BadRequestData`, and Create Entity under a body @context whose `@base` is `true` answers 400
/// `BadRequestData`
/// Clause: 5.5.7, 5.13.2, 6.3.5
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9085_a_body_base_that_is_null_or_relative_is_admitted_and_changes_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    contexts
        .serve("ctx/relative-base.jsonld", &base_document(Some("things/")), Some("application/ld+json"))
        .await?;
    let null_base = broker.with_context(based_context(None)?)?.with_context_delivery(ContextDelivery::LdJsonBody);
    let relative_base = broker
        .with_context(based_context(Some("things/"))?)?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let served = broker.with_context(Context::Single(contexts.reference("ctx/relative-base.jsonld")?))?;
    let stored = HostedContext::add(&broker, &Context::Single(ContextEntry::Inline(base_definition(Some("things/"))?))).await?;
    let linked = broker.with_context(Context::Single(stored.entry()?))?;
    for (label, client, tail) in [
        ("null", &null_base, "a"),
        ("relative", &relative_base, "b"),
        ("served", &served, "c"),
        ("stored", &linked, "d"),
    ] {
        let id = ids.under(tail)?;
        client.entities().create(&ids.entity(&id, None)?).send().await?.done()?;
        let retrieved = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await?;
        expect_that!(retrieved.outcome.body().id, eq(&id), "{label}");
        expect_that!(&retrieved.body, json_equals("$.id", id.as_str()), "{label}");
        ids.expect_attributes(&retrieved.body, "$", label);
    }
    let creations = ids.relative_creations()?;
    creations
        .first()
        .or_fail()?
        .expect_refused(&relative_base, "a relative id under a relative @base")
        .await?;
    let not_a_reference = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(r#"{"@base": true}"#.parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let refused = not_a_reference
        .with_responses()
        .entities()
        .create(&ids.entity(&ids.under("e")?, None)?)
        .send()
        .await;
    expect_that!(
        &refused,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(NOT_AN_IRI_REFERENCE_DETAIL)
    );
    Ok(())
}
