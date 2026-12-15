//! Of two updates of one registration at once, one moving its expiry and one replacing its information, each keeps
//! what the other wrote.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    config::SuiteConfig,
    namespace::Namespace,
    problem::no_content,
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{DateTime, NgsiLdMediaType, OneOrMany},
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
};

/// Pins: in a private tenant, of two Update Context Source Registration requests on one registration, one writing
/// `expiresAt` and one replacing `information`, the second sent while the first one's write is uncommitted, both are
/// answered 204, and Retrieve Context Source Registration answers the new `expiresAt` and the new `information`
/// Clause: 5.5.8, 5.9.3.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_upd_9005_of_two_updates_of_one_registration_at_once_moving_its_expiry_and_replacing_its_information_each_keeps_the_other() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let registration_id = namespace.registration_id(1)?;
    let bus_type = namespace.entity_type("Bus")?;
    let expires_at = "2099-01-01T00:00:00Z".parse::<DateTime>()?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&registration_id);
    let registration = CSourceRegistration::builder(SuiteConfig::get()?.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(namespace.entity_type("Vehicle")?)])
            .build()?])
        .build()?;
    tenant.registrations().register(&registration).send().await?;
    let expiring = RegistrationFragment::builder().expires_at(expires_at).build()?;
    let replacing = RegistrationFragment::builder()
        .information([RegistrationInfo::builder().entities([EntityInfo::new(bus_type.clone())]).build()?])
        .build()?;
    let writer = tenant.with_responses();
    let (expired, replaced) = sent_while_uncommitted(
        &database,
        async { writer.registrations().update(&registration_id, &expiring).send().await },
        async { writer.registrations().update(&registration_id, &replacing).send().await },
    )
    .await?;
    expect_that!(&expired, no_content());
    expect_that!(&replaced, no_content());
    let updated = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(updated.expires_at(), some(eq(&expires_at)));
    expect_that!(updated.information(), len(eq(1)));
    verify_that!(
        updated
            .information()
            .first()
            .and_then(|information| information.entities().first())
            .map(EntityInfo::entity_type),
        some(eq(&OneOrMany::one(bus_type)))
    )
}
