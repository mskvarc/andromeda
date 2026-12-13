//! A Batch Entity Creation on a new tenant with an undefined parameter builds no database for the tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant, wire::api_uri};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::BatchCreate,
    model::{Entity, ErrorType},
};

/// Pins: on the durable broker, a Batch Entity Creation naming a Tenant it does not know, of a valid Vehicle, with the
/// query parameter `unknownParameter=1`, answers 400 `InvalidRequest`, and the broker's server then holds no database
/// bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.7, 6.3.18
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda refuses a request
/// parameter before it resolves the Tenant a creating request names, so a refused one builds no database
#[gtest]
#[tokio::test]
async fn a_ten_prv_9009_a_batch_create_on_a_new_tenant_with_an_undefined_parameter_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicles = [Entity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .property("speed", 55)
        .build()?];
    // Batch Entity Creation defines no `unknownParameter`, so the typed batch is sent to the target as written.
    let request = new
        .client
        .unchecked(&BatchCreate::builder().entities(&vehicles).build())?
        .uri(api_uri(&new.client, "entityOperations/create?unknownParameter=1")?);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
