//! A Create Temporal Evolution on a new tenant with an undefined parameter builds no database for the tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant, wire::api_uri};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::CreateOrUpdateTemporalEvolution,
    model::{ErrorType, Property, evolution::TemporalEntity},
};

/// Pins: on the durable broker, a Create or Update Temporal Evolution naming a Tenant it does not know, of a valid
/// Vehicle, with the query parameter `unknownParameter=1`, answers 400 `InvalidRequest`, and the broker's server then
/// holds no database bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.11, 6.3.18
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda refuses a request
/// parameter before it resolves the Tenant a creating request names, so a refused one builds no database
#[gtest]
#[tokio::test]
async fn a_ten_prv_9014_a_temporal_create_on_a_new_tenant_with_an_undefined_parameter_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle = TemporalEntity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .property("speed", Property::builder(55).observed_at("2024-01-01T00:00:00Z".parse()?))
        .build()?;
    // Create or Update Temporal Evolution defines no `unknownParameter`, so the typed create is sent to the target as
    // written.
    let request = new
        .client
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&vehicle).build())?
        .uri(api_uri(&new.client, "temporal/entities?unknownParameter=1")?);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
