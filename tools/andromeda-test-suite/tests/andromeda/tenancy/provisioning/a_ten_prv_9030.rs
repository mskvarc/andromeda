//! A valid Register Context Source on a new tenant builds the tenant's database and registers it.

use andromeda_test_suite::{config::SuiteConfig, paced_resend::resent_while_paced, problem::answered, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: on the durable broker, a Register Context Source of Vehicles naming a Tenant it does not know answers 201,
/// the broker's server then holds one database bearing the Tenant's name, the one its registry row names, and Retrieve
/// Context Source Registration on the Tenant answers the registration
/// Clause: 5.5.10, 5.9.2, 5.10.1
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda builds the database of
/// a Tenant a creating request names once the request is admitted, and registers the Tenant
#[gtest]
#[tokio::test]
async fn a_ten_prv_9030_a_valid_registration_on_a_new_tenant_builds_its_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let registration_id = new.namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(SuiteConfig::get()?.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(new.namespace.entity_type("Vehicle")?)])
            .build()?])
        .build()?;
    let created = resent_while_paced(async || new.client.with_responses().registrations().register(&registration).send().await).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    new.expect_provisioned().await?;
    let retrieved = new
        .client
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(retrieved.id(), eq(&registration_id));
    Ok(())
}
