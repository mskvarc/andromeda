//! A Create Entity on a new tenant whose body is no JSON document builds no database for the tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use bytes::Bytes;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::CreateEntity,
    model::{Entity, ErrorType},
};

/// Pins: on the durable broker, a Create Entity naming a Tenant it does not know, whose body is `{`, answers 400
/// `InvalidRequest`, and the broker's server then holds no database bearing the Tenant's name and its registry no row
/// for the Tenant
/// Clause: 5.5.10, 5.6.1, 5.5.4
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9001_a_create_entity_on_a_new_tenant_whose_body_is_no_json_document_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle = Entity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .build()?;
    // The body is not JSON, which no typed operation writes, so it replaces the body of the typed create.
    let request = new
        .client
        .unchecked(&CreateEntity::builder().entity(&vehicle).build())?
        .body(Bytes::from_static(b"{"));
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
