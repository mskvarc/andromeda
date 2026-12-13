//! A Create Temporal Evolution on a new tenant holding an instant past microseconds builds no database for the
//! tenant.

use andromeda_test_suite::{problem::problem, unprovisioned_tenant::UnprovisionedTenant};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, operation::CreateOrUpdateTemporalEvolution},
    model::{ErrorType, Lossless, Property, RawJson, evolution::TemporalEntity},
};

/// Pins: on the durable broker, a Create or Update Temporal Evolution naming a Tenant it does not know, whose `speed`
/// instance has an `observedAt` with seven fraction digits, answers 400 `BadRequestData`, and the broker's server then
/// holds no database bearing the Tenant's name and its registry no row for the Tenant
/// Clause: 5.5.10, 5.6.11, 5.5.4, 4.6.3
/// Tenant: private (the subject is whether a request builds a tenant's database)
/// Recorded: clause 5.5.10 makes implicit Tenant creation an implementation option; Andromeda judges a creating
/// request naming a Tenant it does not know before it builds the Tenant's database, so a refused one builds none
#[gtest]
#[tokio::test]
async fn a_ten_prv_9013_a_temporal_create_on_a_new_tenant_holding_an_instant_past_microseconds_builds_no_database() -> Result<()> {
    let new = UnprovisionedTenant::fresh().await?;
    let vehicle = TemporalEntity::builder()
        .id(new.namespace.urn("Vehicle", 1)?)
        .entity_type(new.namespace.entity_type("Vehicle")?)
        .property("speed", Property::builder(55).observed_at("2024-01-01T00:00:00Z".parse()?))
        .build()?;
    // The model refuses it (invalid timestamp at speed), so `speed` is written as text.
    let speed: RawJson = r#"[{"type": "Property", "value": 55, "observedAt": "2024-01-01T00:00:00.1234567Z"}]"#.parse()?;
    let document = UncheckedDocument::try_from(vehicle.render(Lossless::Normalized))?.set_member("speed", &speed);
    let request = new
        .client
        .unchecked(&CreateOrUpdateTemporalEvolution::builder().entity(&vehicle).build())?
        .document(&document);
    let answer = new.client.send_unchecked(request).await;
    expect_that!(&answer, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    new.expect_unprovisioned().await
}
