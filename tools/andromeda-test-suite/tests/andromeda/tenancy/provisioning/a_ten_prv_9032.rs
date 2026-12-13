//! A Create Entity on a new tenant whose user `@context` declares a scoped context builds no database for the tenant.

use andromeda_test_suite::{core_context::core_entry, problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::ContextDelivery,
    model::{Context, ContextEntry, Entity, ErrorType, InlineContext},
};

/// Pins: on the durable broker, a Create Entity naming a Tenant it does not know, whose body @context defines gear
/// with a scoped @context, answers 400 `BadRequestData`, and the broker's server then holds no database bearing the
/// Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.1, 5.5.7, 4.4
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, its @context included, so a
/// refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9032_a_create_entity_on_a_new_tenant_under_a_scoped_user_context_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let namespace = &new.namespace;
    let scoped = ContextEntry::Inline(
        format!(r#"{{"gear": {{"@id": "https://example.org/{namespace}/gear", "@context": {{"observedAt": "https://example.org/{namespace}/rewritten"}}}}}}"#)
            .parse::<InlineContext>()?,
    );
    let body_context = new
        .client
        .with_context(Context::Multiple(vec![core_entry()?, scoped]))?
        .with_context_delivery(ContextDelivery::LdJsonBody);
    let device = Entity::builder()
        .id(namespace.urn("Device", 1)?)
        .entity_type(namespace.entity_type("Device")?)
        .property("gear", 3)
        .build()?;
    let answer = body_context.with_responses().entities().create(&device).send().await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    new.expect_unprovisioned().await
}
