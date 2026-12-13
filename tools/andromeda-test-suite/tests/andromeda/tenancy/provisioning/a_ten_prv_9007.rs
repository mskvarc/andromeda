//! A Batch Entity Creation on a new tenant whose entity id is no URI builds no database for the tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::BatchCreate},
    model::{Entity, ErrorType, Lossless, RawJson},
};

/// Pins: on the durable broker, a Batch Entity Creation naming a Tenant it does not know, of one Entity whose `id` is
/// `bare-name`, answers 400 `BadRequestData`, and the broker's server then holds no database bearing the Tenant's name
/// and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.7, 5.5.4, Table 5.2.17-1
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9007_a_batch_create_on_a_new_tenant_whose_entity_id_is_no_uri_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicles = [Entity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .build()?];
    // The model refuses an id that is no URI, so `id` is written as text.
    let id: RawJson = r#""bare-name""#.parse()?;
    let documents = vehicles
        .iter()
        .map(|vehicle| UncheckedDocument::from_entity(vehicle, Lossless::Normalized).set_member("id", &id))
        .collect::<Vec<_>>();
    let request = new.client.unchecked(&BatchCreate::builder().entities(&vehicles).build())?.documents(&documents);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    new.expect_unprovisioned().await
}
