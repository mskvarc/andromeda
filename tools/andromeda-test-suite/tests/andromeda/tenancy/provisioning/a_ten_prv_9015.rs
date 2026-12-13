//! A valid Create Temporal Evolution on a new tenant builds the tenant's database and registers it.

use andromeda_test_suite::{paced_resend::resent_while_paced, problem::answered, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Property, evolution::TemporalEntity},
};

/// Pins: on the durable broker, a Create or Update Temporal Evolution of a Vehicle with one speed observation naming a
/// Tenant it does not know answers 201, the broker's server then holds one database bearing the Tenant's name, the one
/// its registry row names, and Retrieve Temporal Evolution on the Tenant answers the Vehicle
/// Clause: 5.5.10, 5.6.11, 5.7.3
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda builds the database of
/// a Tenant a creating request names once the request is admitted, and registers the Tenant
#[gtest]
#[tokio::test]
async fn a_ten_prv_9015_a_valid_temporal_create_on_a_new_tenant_builds_its_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle_id = new.namespace.urn("Vehicle", 1)?;
    let vehicle = TemporalEntity::builder()
        .id(vehicle_id.clone())
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .property("speed", Property::builder(55).observed_at("2024-01-01T00:00:00Z".parse()?))
        .build()?;
    let created = resent_while_paced(async || new.client.with_responses().temporal().create_or_update(&vehicle).send().await).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    new.expect_provisioned().await?;
    let retrieved = new
        .client
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(&retrieved.body().id, eq(&vehicle_id));
    Ok(())
}
