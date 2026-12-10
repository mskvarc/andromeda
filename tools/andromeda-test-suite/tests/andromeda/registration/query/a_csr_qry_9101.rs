//! Query Context Source Registrations lists the matching registrations after the server ended every idle session of
//! the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    config::SuiteConfig,
    identity_matcher::has_id,
    namespace::Namespace,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationInfo},
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding two registrations of one Hive
/// each, once the server has ended every session of the tenant's database while they sat idle (at least one), Query
/// Context Source Registrations of the Hive type answers both
/// Clause: 5.10.2
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_csr_qry_9101_query_registrations_lists_them_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let config = SuiteConfig::get()?;
    let hive_type = namespace.entity_type("Hive")?;
    let ids = [namespace.registration_id(1)?, namespace.registration_id(2)?];
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&tenant).registration(&ids[0]).registration(&ids[1]);
    for (number, id) in (1..).zip(&ids) {
        let registration = CSourceRegistration::builder(config.unreachable_origin().as_str())
            .id(id.clone())
            .information([RegistrationInfo::builder()
                .entities([EntityInfo::new(hive_type.clone()).with_id(namespace.urn("Hive", number)?)])
                .build()?])
            .build()?;
        tenant.registrations().register(&registration).send().await?;
    }
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    expect_that!(ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?, gt(0));
    let page = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .query()
        .entity_type(&hive_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(2)));
    expect_that!(page.items(), contains(has_id(&ids[0])));
    expect_that!(page.items(), contains(has_id(&ids[1])));
    Ok(())
}
