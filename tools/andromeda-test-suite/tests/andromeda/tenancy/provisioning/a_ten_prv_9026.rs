//! A Register Context Source on a new tenant whose body is no JSON document builds no database for the tenant.

use andromeda_test_suite::{config::SuiteConfig, problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use bytes::Bytes;
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::operation::RegisterContextSource,
    model::ErrorType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: on the durable broker, a Register Context Source naming a Tenant it does not know, whose body is `{`, answers
/// 400 `InvalidRequest`, and the broker's server then holds no database bearing the Tenant's name and its registry no
/// row for the Tenant
/// Clause: 5.5.10, 5.9.2, 5.5.4
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9026_a_registration_on_a_new_tenant_whose_body_is_no_json_document_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let registration = CSourceRegistration::builder(SuiteConfig::get()?.unreachable_origin().as_str())
        .id(new.namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(new.namespace.entity_type("Vehicle")?)])
            .build()?])
        .build()?;
    // The body is not JSON, which no typed operation writes, so it replaces the body of the typed registration.
    let request = new
        .client
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .body(Bytes::from_static(b"{"));
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::InvalidRequest));
    new.expect_unprovisioned().await
}
