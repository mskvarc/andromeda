//! A provisional tenant whose database an unfinished drop left invalid is retired, and its next write creates it afresh.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    entity_matcher::has_attribute,
    eventually::{Poll, delivery_deadline, eventually},
    namespace::Namespace,
    problem::{answered, problem},
    tenant_catalogue::TenantCatalogue,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::{UncheckedDocument, headers::Accept, operation::CreateEntity},
    model::{Entity, ErrorType, Lossless, NgsiLdMediaType, RawJson},
};
use std::time::Duration;

/// The `tenancy.provisional_tenant_lifetime` of the retiring broker.
const PROVISIONAL_LIFETIME: Duration = Duration::from_secs(31);

/// Pins: on a broker retiring a provisional Tenant untouched for 31 s, a Create Entity on a new Tenant refused with
/// 400 `BadRequestData` for an `observedAt` with seven fraction digits leaves the Tenant registered with a database;
/// once the server marks that database invalid, as a `DROP DATABASE` a server restart cut short leaves it, the broker
/// drops the database and removes the Tenant's registry row within those 31 s and one delivery deadline, and a Create
/// Entity of a Vehicle with speed 55 on the Tenant then answers 201 and Retrieve Entity answers it with speed 55
/// Clause: 5.5.10, 5.6.1, 5.7.1
/// Tenant: private (the subject is retiring a tenant's database)
/// Recorded: Andromeda deployment, not v1.9.1: clause 5.5.10 makes implicit Tenant creation an implementation option;
/// Andromeda prepares the database of a Tenant a creating operation names before the operation runs, and drops it with
/// the Tenant's registry row once it has held no information for `tenancy.provisional_tenant_lifetime`, an invalid
/// database included, since no request can read one
#[gtest]
#[tokio::test]
async fn a_ten_ret_9001_a_provisional_tenant_whose_database_an_unfinished_drop_left_invalid_is_retired_and_created_afresh() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::client(BrokerRole::Retiring)?;
    let tenant_name = namespace.tenant()?;
    let tenant = broker.with_tenant(tenant_name.clone());
    let catalogue = TenantCatalogue::of(BrokerRole::Retiring)?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(namespace.entity_type("Vehicle")?)
        .property("speed", 55)
        .build()?;
    // The model refuses it (invalid timestamp at speed), so `speed` is written as text.
    let speed: RawJson = r#"{"type": "Property", "value": 55, "observedAt": "2024-01-01T00:00:00.1234567Z"}"#.parse()?;
    let document = UncheckedDocument::from_entity(&vehicle, Lossless::Normalized).set_member("speed", &speed);
    let request = tenant.unchecked(&CreateEntity::builder().entity(&vehicle).build())?.document(&document);
    let refused = tenant.send_unchecked(request).await;
    expect_that!(&refused, problem(StatusCode::BAD_REQUEST, ErrorType::BadRequestData));
    let database = catalogue.registered_database(&tenant_name).await?.or_fail()?;
    expect_that!(catalogue.holds(&database).await?, eq(true));
    catalogue.mark_invalid(&database).await?;
    eventually(PROVISIONAL_LIFETIME + delivery_deadline(), || async {
        match catalogue.registered_database(&tenant_name).await {
            Ok(None) => Poll::Ready(Ok(())),
            Ok(Some(held)) => Poll::Pending(format!("the registry still holds the tenant with database {held}")),
            Err(error) => Poll::Ready(Err(error)),
        }
    })
    .await??;
    expect_that!(catalogue.holds(&database).await?, eq(false));
    let created = tenant.with_responses().entities().create(&vehicle).send().await;
    expect_that!(&created, answered(StatusCode::CREATED));
    let retrieved = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(&vehicle_id)
        .send()
        .await?;
    expect_that!(retrieved.body(), has_attribute("speed", any_attribute().value(55)));
    Ok(())
}
