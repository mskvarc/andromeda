//! A Register Context Source on a new tenant whose id is no URI builds no database for the tenant.

use andromeda_test_suite::{config::SuiteConfig, problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::RegisterContextSource},
    model::{ErrorType, RawJson},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: on the durable broker, a Register Context Source naming a Tenant it does not know, whose `id` is
/// `bare-name`, answers 400 `BadRequestData`, and the broker's server then holds no database bearing the Tenant's name
/// and its registry no row for the Tenant
/// Clause: 5.5.10, 5.9.2, 5.5.4, Table 5.2.9-1
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9027_a_registration_on_a_new_tenant_whose_id_is_no_uri_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let registration = CSourceRegistration::builder(SuiteConfig::get()?.unreachable_origin().as_str())
        .id(new.namespace.registration_id(1)?)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(new.namespace.entity_type("Vehicle")?)])
            .build()?])
        .build()?;
    // The model refuses an id that is no URI, so `id` is written as text.
    let id: RawJson = r#""bare-name""#.parse()?;
    let document = UncheckedDocument::try_from(registration.render())?.set_member("id", &id);
    let request = new
        .client
        .unchecked(&RegisterContextSource::builder().registration(&registration).build())?
        .document(&document);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    new.expect_unprovisioned().await
}
