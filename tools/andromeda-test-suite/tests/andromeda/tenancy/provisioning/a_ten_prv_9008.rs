//! A Batch Entity Creation on a new tenant every entity of which is refused builds no database for the tenant.

use andromeda_test_suite::{partial_outcome::reported, report_matcher::batch_error, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use ngsi_ld::{
    http::{BatchOperationResult, UncheckedDocument, operation::BatchCreate},
    model::{Entity, ErrorType, Lossless, RawJson},
};

/// Pins: on the durable broker, a Batch Entity Creation naming a Tenant it does not know, of one Entity whose `speed`
/// has an `observedAt` with seven fraction digits, answers 207 with no success and one `BadRequestData` error, and the
/// broker's server then holds no database bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.7, 5.5.4, 4.6.3
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a batch every Entity of which
/// is refused builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9008_a_batch_create_on_a_new_tenant_every_entity_of_which_is_refused_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicles = [Entity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .build()?];
    // The model refuses it (invalid timestamp at speed), so `speed` is written as text.
    let speed: RawJson = r#"{"type": "Property", "value": 55, "observedAt": "2024-01-01T00:00:00.1234567Z"}"#.parse()?;
    let documents = vehicles
        .iter()
        .map(|vehicle| UncheckedDocument::from_entity(vehicle, Lossless::Normalized).set_member("speed", &speed))
        .collect::<Vec<_>>();
    let request = new.client.unchecked(&BatchCreate::builder().entities(&vehicles).build())?.documents(&documents);
    let answer = new.client.send_unchecked(request).await;
    let report: BatchOperationResult = reported(answer)?;
    expect_that!(&report.success, len(eq(0)));
    expect_that!(&report.errors, len(eq(1)));
    expect_that!(&report.errors, each(batch_error().problem(ErrorType::BadRequestData)));
    new.expect_unprovisioned().await
}
