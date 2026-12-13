//! A valid Batch Entity Creation on a new tenant builds the tenant's database and registers it.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    entity_matcher::has_attribute,
    paced_resend::resent_while_paced,
    problem::answered,
    unprovisioned_tenant::UnprovisionedTenant,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
};

/// Pins: on the durable broker, a Batch Entity Creation of a Vehicle with speed 55 naming a Tenant it does not know
/// answers 201, the broker's server then holds one database bearing the Tenant's name, the one its registry row
/// names, and Retrieve Entity on the Tenant answers the Vehicle with speed 55
/// Clause: 5.5.10, 5.6.7, 5.7.1
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda builds the database of
/// a Tenant a creating request names once the request is admitted, and registers the Tenant
#[gtest]
#[tokio::test]
async fn a_ten_prv_9010_a_valid_batch_create_on_a_new_tenant_builds_its_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle_id = new.namespace.urn("Vehicle", 1)?;
    let vehicles = [Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .property("speed", 55)
        .build()?];
    let created = resent_while_paced(async || new.client.with_responses().entities().batch_create(&vehicles).send().await).await;
    expect_that!(&created, answered(StatusCode::CREATED));
    new.expect_provisioned().await?;
    let retrieved = new
        .client
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(55)));
    Ok(())
}
