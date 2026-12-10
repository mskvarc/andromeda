//! Registrations are created and read after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    config::SuiteConfig,
    identity_matcher::has_id,
    namespace::Namespace,
    problem::answered,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, Register Context Source of a Hive
/// answers 201; once the server has ended every session of the tenant's database while they sat idle (at least one),
/// Retrieve Context Source Registration answers it with the same id and the Hive it registers; once it has ended them
/// again, Register Context Source of a second registration answers 201
/// Clause: 5.9.2, 5.10.1
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first and runs
/// once more on a probed one when the session turns out to have ended, and a transaction begins once more on a probed
/// one when its `BEGIN` finds the session ended
#[gtest]
#[tokio::test]
async fn a_csr_cre_9009_registrations_are_created_and_read_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let config = SuiteConfig::get()?;
    let hive_type = namespace.entity_type("Hive")?;
    let hive_id = namespace.urn("Hive", 1)?;
    let registration_id = namespace.registration_id(1)?;
    let registration_2_id = namespace.registration_id(2)?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&tenant).registration(&registration_id).registration(&registration_2_id);
    let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(hive_type.clone()).with_id(hive_id.clone())])
            .build()?])
        .build()?;
    let registered = tenant.with_responses().registrations().register(&registration).send().await;
    expect_that!(&registered, answered(StatusCode::CREATED));
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let retrieved = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(retrieved, has_id(&registration_id));
    expect_that!(
        retrieved
            .information()
            .first()
            .and_then(|info| info.entities().first())
            .and_then(EntityInfo::id),
        some(eq(&hive_id))
    );
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let registration_2 = CSourceRegistration::builder(config.unreachable_origin().as_str())
        .id(registration_2_id)
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(hive_type).with_id(namespace.urn("Hive", 2)?)])
            .build()?])
        .build()?;
    let registered_2 = tenant.with_responses().registrations().register(&registration_2).send().await;
    expect_that!(&registered_2, answered(StatusCode::CREATED));
    Ok(())
}
