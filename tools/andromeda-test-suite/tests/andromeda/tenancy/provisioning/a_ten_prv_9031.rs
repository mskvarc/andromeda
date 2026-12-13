//! A Create Entity on a new tenant under an `@context` nothing serves builds no database for the tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant, unreachable_context::unreachable_context};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::model::{Entity, ErrorType};

/// Pins: on the durable broker, a Create Entity naming a Tenant it does not know, under a Link naming an @context on
/// an origin nothing serves, answers 504 `LdContextNotAvailable`, and the broker's server then holds no database
/// bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.1, 5.5.6, 5.5.7
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, its @context included, so a
/// refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9031_a_create_entity_on_a_new_tenant_under_an_unretrievable_context_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle = Entity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .property("speed", 55)
        .build()?;
    let linked = new.client.with_context(unreachable_context("unreachable.jsonld")?)?;
    let answer = linked.with_responses().entities().create(&vehicle).send().await;
    expect_that!(&answer, problem(StatusCode::GATEWAY_TIMEOUT, ErrorType::LdContextNotAvailable));
    new.expect_unprovisioned().await
}
