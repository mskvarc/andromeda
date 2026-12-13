//! A Create Entity on a new tenant whose id is no URI builds no database for the tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, RawJson},
};

/// Pins: on the durable broker, a Create Entity naming a Tenant it does not know, whose Entity `id` is `bare-name`,
/// answers 400 `BadRequestData`, and the broker's server then holds no database bearing the Tenant's name and its
/// registry no row for the Tenant
/// Clause: 5.5.10, 5.6.1, 5.5.4, 4.5.1
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9002_a_create_entity_on_a_new_tenant_whose_id_is_no_uri_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle = Entity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .build()?;
    // The model refuses an id that is no URI, so `id` is written as text.
    let id: RawJson = r#""bare-name""#.parse()?;
    let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("id", &id);
    let request = new.client.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    new.expect_unprovisioned().await
}
