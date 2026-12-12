//! A base an imported context sets is admitted and changes nothing.

use andromeda_test_suite::{
    attribute_matcher::property,
    base_identifiers::BaseIdentifiers,
    body_json::json_equals,
    broker,
    core_context::under_inline_context,
    entity_matcher::has_attribute,
    namespace::Namespace,
    outcome::Done,
    problem::{answered, problem},
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Context, ErrorType, NgsiLdMediaType},
};
use sonic_rs::json;

/// Pins: Create Entity under a body @context `[{"@import": <url>}, core]`, where the served document at `<url>` defines
/// `speed` and sets `@base` to the relative reference `things/`, to `null` or to the absolute base the identifiers lie
/// under, answers 201, and Retrieve Entity answers each Entity with its identifiers as written, with `speed` as the IRI
/// the imported document defines under the core @context and as `speed` under a Link header naming that document,
/// while Create Entity under a body @context importing a document whose `@base` is `true` or `a b` answers 400
/// `BadRequestData` and Retrieve Entity of its identifier answers 404
/// Clause: 5.5.6, 5.5.7, 6.3.5
#[gtest]
#[tokio::test]
async fn n_ctx_exp_9110_a_base_an_imported_context_sets_is_admitted_and_changes_nothing() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let speed = format!("https://test.andromeda/{namespace}/speed");
    for (label, base) in [("relative", json!("things/")), ("null", json!(null)), ("absolute", json!(ids.base()))] {
        let path = format!("ctx/{label}-base.jsonld");
        let document = json!({"@context": {"@base": base, "speed": speed}});
        let url = contexts.serve(&path, &document.to_string(), Some("application/ld+json")).await?;
        let importing = under_inline_context(&broker, &json!({"@import": url.as_str()}).to_string())?;
        let id = ids.under(label)?;
        importing.entities().create(&ids.entity(&id, None)?).send().await?.done()?;
        let retrieved = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await?;
        expect_that!(retrieved.outcome.body().id, eq(&id), "{label}");
        expect_that!(&retrieved.body, json_equals("$.id", id.as_str()), "{label}");
        expect_that!(retrieved.outcome.body(), has_attribute(&speed, property().value(3)), "{label}");
        ids.expect_attributes(&retrieved.body, "$", label);
        let linked = broker.with_context(Context::Single(contexts.reference(&path)?))?;
        let under_link = linked.with_accept(Accept::new(NgsiLdMediaType::Json)).entities().retrieve(&id).send().await?;
        expect_that!(under_link.body(), has_attribute("speed", property().value(3)), "{label}");
    }
    for (label, base) in [("boolean", json!(true)), ("spaced", json!("a b"))] {
        let document = json!({"@context": {"@base": base, "speed": speed}});
        let url = contexts
            .serve(&format!("ctx/{label}-base.jsonld"), &document.to_string(), Some("application/ld+json"))
            .await?;
        let importing = under_inline_context(&broker, &json!({"@import": url.as_str()}).to_string())?;
        let id = ids.under(label)?;
        let refused = importing.with_responses().entities().create(&ids.entity(&id, None)?).send().await;
        expect_that!(&refused, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData), "{label}");
        let absent = broker
            .with_responses()
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .retrieve(&id)
            .send()
            .await;
        expect_that!(&absent, answered(StatusCode::NOT_FOUND), "{label}");
    }
    Ok(())
}
