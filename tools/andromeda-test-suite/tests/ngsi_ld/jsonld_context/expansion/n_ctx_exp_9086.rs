//! A relative vocabulary beside a body base expands as the same context does when referenced.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    broker,
    core_context::core_entry,
    namespace::Namespace,
    problem::problem,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::ContextDelivery,
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext},
};
use serde_json::json;

/// The detail of the refusal of the context where it is written in the body.
const BODY_DETAIL: &str = r#"the @context cannot define the term "speed": invalid IRI mapping"#;

/// Pins: Create Entity with absolute identifiers and a `speed` Property answers 400 `BadRequestData`, whether the
/// @context `{"@base": <base>, "@vocab": "", "speed": "fast"}` is written in the body beside the core @context or served
/// as a document a Link header names, since a relative `@vocab` maps no term to an IRI
/// Clause: 5.5.7, 5.5.6
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9086_a_relative_vocabulary_beside_a_body_base_expands_as_the_same_context_does_when_referenced() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let definition = json!({"@base": format!("https://test.andromeda/{namespace}/"), "@vocab": "", "speed": "fast"});
    contexts
        .serve(
            "ctx/relative-vocabulary.jsonld",
            &json!({"@context": definition}).to_string(),
            Some("application/ld+json"),
        )
        .await?;
    let fast = Entity::builder()
        .id(ids.e1.clone())
        .entity_type(ids.entity_type.clone())
        .property("speed", 3)
        .build()?;
    let in_body = broker
        .with_context(Context::Multiple(vec![
            ContextEntry::Inline(definition.to_string().parse::<InlineContext>()?),
            core_entry()?,
        ]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    expect_that!(
        &in_body.with_responses().entities().create(&fast).send().await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(BODY_DETAIL),
        "body @context"
    );
    let referenced = broker.with_context(Context::Single(contexts.reference("ctx/relative-vocabulary.jsonld")?))?;
    let url = contexts.url("ctx/relative-vocabulary.jsonld")?;
    expect_that!(
        &referenced.with_responses().entities().create(&fast).send().await,
        problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData).with_detail(&format!("invalid JSON-LD context at {url}: {BODY_DETAIL}")),
        "referenced @context"
    );
    Ok(())
}
