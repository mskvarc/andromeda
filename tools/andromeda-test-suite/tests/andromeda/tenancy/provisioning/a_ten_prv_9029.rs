//! A Register Context Source on a new tenant with an undefined parameter builds no database for the tenant.

use andromeda_test_suite::{config::SuiteConfig, problem::problem, unprovisioned_tenant::UnprovisionedTenant, wire::api_uri};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::RegisterContextSource,
    model::ErrorType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: on the durable broker, a Register Context Source naming a Tenant it does not know, of a valid registration,
/// with the query parameter `unknownParameter=1`, answers 400 `InvalidRequest`, and the broker's server then holds no
/// database bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.9.2, 6.3.20
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda refuses a request
/// parameter before it resolves the Tenant a creating request names, so a refused one builds no database
#[gtest]
#[tokio::test]
async fn a_ten_prv_9029_a_registration_on_a_new_tenant_with_an_undefined_parameter_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let registration = CSourceRegistration::builder(SuiteConfig::get()?.unreachable_origin().as_str())
        .id(new.namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(new.namespace.entity_type("Vehicle")?)])
            .build()?])
        .build()?;
    // Register Context Source defines no parameter, so the typed registration is sent to the target as written.
    let request = new
        .client
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .uri(api_uri(&new.client, "csourceRegistrations?unknownParameter=1")?);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
