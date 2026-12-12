//! A post query under a body context importing a base answers the stored identifiers.

use andromeda_test_suite::{
    base_identifiers::BaseIdentifiers,
    broker::{self, BrokerClient},
    core_context::core_entry,
    namespace::Namespace,
    outcome::Done,
    remote_context::RemoteContexts,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::ContextDelivery,
    model::{Context, ContextEntry, InlineContext, NgsiLdMediaType},
};
use sonic_rs::{Value, json};

/// Create the shared entity under a body @context `[{"@import": <url>}, core]`, where the served document at `<url>`
/// defines `speed` and sets the `@base` that `base` gives for the identifiers, and require Query Entities by POST under
/// the same @context to answer it with its identifiers as stored.
async fn expect_queried_under_import(broker: &BrokerClient, contexts: &RemoteContexts, label: &str, base: fn(&BaseIdentifiers) -> Value) -> Result<()> {
    let namespace = Namespace::fresh();
    let ids = BaseIdentifiers::under_base(&namespace)?;
    let document = json!({"@context": {"@base": base(&ids), "speed": format!("https://test.andromeda/{namespace}/speed")}});
    let url = contexts
        .serve(&format!("ctx/{namespace}.jsonld"), &document.to_string(), Some("application/ld+json"))
        .await?;
    let importing = json!({"@import": url.as_str()}).to_string().parse::<InlineContext>()?;
    let context = Context::Multiple(vec![ContextEntry::Inline(importing), core_entry()?]);
    let client = broker.with_context(context.clone())?.with_context_delivery(ContextDelivery::LdJsonBody);
    client.entities().create(&ids.entity(&ids.e1, None)?).send().await?.done()?;
    let json = ids.query_entities(&client, NgsiLdMediaType::Json).await?;
    ids.expect_entities(&json, &format!("{label}, application/json"));
    let json_ld = ids.query_entities(&client, NgsiLdMediaType::JsonLd).await?;
    ids.expect_entities(&json_ld, &format!("{label}, application/ld+json"));
    let entity = json_ld.outcome.items().first().or_fail()?;
    expect_that!(entity.context.as_ref(), some(eq(&context)), "{label}");
    Ok(())
}

/// Pins: Query Entities by POST selecting the Entity by type and id under a body @context `[{"@import": <url>}, core]`,
/// where the served document at `<url>` defines `speed` and sets `@base` to the base the identifiers lie under, to the
/// relative reference `things/` or to `null`, answers 200 with the one Entity created under that @context, whose `id`,
/// `object`, `datasetId` and `objectList` entries are the stored URIs byte for byte and whose `speed` is read by the
/// imported term, as `application/json` and as `application/ld+json`, the latter with the request's @context
/// Clause: 5.2.4, 5.2.6, 5.2.37, 5.5.7, 6.3.6
#[gtest]
#[tokio::test]
async fn n_ctx_cmp_9026_a_post_query_under_an_imported_base_answers_stored_identifiers() -> Result<()> {
    let broker = broker::front()?;
    let contexts = RemoteContexts::start().await?;
    expect_queried_under_import(&broker, &contexts, "absolute", |ids| json!(ids.base())).await?;
    expect_queried_under_import(&broker, &contexts, "relative", |_| json!("things/")).await?;
    expect_queried_under_import(&broker, &contexts, "null", |_| json!(null)).await?;
    Ok(())
}
