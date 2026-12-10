//! The registration expiry sweep advances the change clock only when it deletes a registration.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    change_clock_revision::change_clock_revision,
    cleanup::Cleanup,
    config::SuiteConfig,
    eventually::retried,
    namespace::Namespace,
    tenant_management::database_of,
};
use chrono::{TimeDelta, Utc};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, EntityTypeName, NgsiLdMediaType},
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};
use std::time::Duration;
use tokio::time::{Instant, sleep};

/// How long the tenant is used between two reads of the clock: three ticks of the stack's one-second sweep.
const SWEEPS: Duration = Duration::from_secs(3);

/// Query `vehicle_type` in `tenant` every 200 ms for [`SWEEPS`]. A tenant used within the sweep's cadence runs every
/// tick of the sweep without first reading whether a registration is due.
async fn use_through_sweeps(tenant: &BrokerClient, vehicle_type: &EntityTypeName) -> Result<()> {
    let until = Instant::now() + SWEEPS;
    while Instant::now() < until {
        tenant
            .with_accept(Accept::new(NgsiLdMediaType::Json))
            .entities()
            .query()
            .entity_type(vehicle_type)
            .send()
            .await?;
        sleep(Duration::from_millis(200)).await;
    }
    Ok(())
}

/// Pins: in a private tenant used throughout, the context source change clock keeps its revision over three sweeps
/// while the tenant holds no registration, advances once when a registration without `expiresAt` is created and keeps
/// its revision over three more sweeps, advances once when a registration expiring two seconds later is created, once
/// more when the sweep deletes it, and not again over three further sweeps
/// Clause: 5.9.2.4
/// Tenant: private (it reads the tenant's change clock, which every registration write of the tenant advances)
#[gtest]
#[tokio::test]
async fn a_csr_exp_9001_the_registration_expiry_sweep_advances_the_change_clock_only_when_it_deletes_a_registration() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let config = SuiteConfig::get()?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let lasting_id = namespace.registration_id(1)?;
    let expiring_id = namespace.registration_id(2)?;
    let opened = change_clock_revision(BrokerRole::Durable, &database).await?;
    use_through_sweeps(&tenant, &vehicle_type).await?;
    expect_that!(change_clock_revision(BrokerRole::Durable, &database).await?, eq(opened));
    let lasting = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(lasting_id.clone())
        .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
        .build()?;
    tenant.registrations().register(&lasting).send().await?;
    let _lasting_cleanup = Cleanup::of(&tenant).registration(&lasting_id);
    expect_that!(change_clock_revision(BrokerRole::Durable, &database).await?, eq(opened + 1));
    use_through_sweeps(&tenant, &vehicle_type).await?;
    expect_that!(change_clock_revision(BrokerRole::Durable, &database).await?, eq(opened + 1));
    let in_2_seconds: DateTime = (Utc::now() + TimeDelta::seconds(2)).format("%Y-%m-%dT%H:%M:%SZ").to_string().parse()?;
    let expiring = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(expiring_id)
        .information([RegistrationInfo::builder().entities([EntityInfo::new(vehicle_type.clone())]).build()?])
        .expires_at(in_2_seconds)
        .build()?;
    tenant.registrations().register(&expiring).send().await?;
    expect_that!(change_clock_revision(BrokerRole::Durable, &database).await?, eq(opened + 2));
    // The sweep that deletes the expiring registration draws one revision for its deletion.
    retried(async || {
        verify_that!(change_clock_revision(BrokerRole::Durable, &database).await?, eq(opened + 3))?;
        Ok(())
    })
    .await?;
    use_through_sweeps(&tenant, &vehicle_type).await?;
    expect_that!(change_clock_revision(BrokerRole::Durable, &database).await?, eq(opened + 3));
    Ok(())
}
