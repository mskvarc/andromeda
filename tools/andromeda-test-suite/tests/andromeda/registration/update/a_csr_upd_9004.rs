//! Of two updates of one registration at once, one naming it and one describing it, each keeps what the other wrote.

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
    model::NgsiLdMediaType,
    registration::{CSourceRegistration, EntityInfo, RegistrationFragment, RegistrationInfo},
};

/// Pins: in a private tenant, of two Update Context Source Registration requests on one registration, one writing
/// `registrationName` and one writing `description`, the second sent while the first one's write is uncommitted, both
/// are answered 204, and Retrieve Context Source Registration answers both new values
/// Clause: 5.5.8, 5.9.3.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_upd_9004_of_two_updates_of_one_registration_at_once_naming_and_describing_it_each_keeps_the_other() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let registration_id = namespace.registration_id(1)?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&registration_id);
    let registration = CSourceRegistration::builder(SuiteConfig::get()?.unreachable_origin().as_str())
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(namespace.entity_type("Vehicle")?)])
            .build()?])
        .build()?;
    tenant.registrations().register(&registration).send().await?;
    let naming = RegistrationFragment::builder().registration_name("first").build()?;
    let describing = RegistrationFragment::builder().description("second").build()?;
    let writer = tenant.with_responses();
    let (named, described) = sent_while_uncommitted(
        &database,
        async { writer.registrations().update(&registration_id, &naming).send().await },
        async { writer.registrations().update(&registration_id, &describing).send().await },
    )
    .await?;
    expect_that!(&named, no_content());
    expect_that!(&described, no_content());
    let updated = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .registrations()
        .retrieve(&registration_id)
        .send()
        .await?;
    expect_that!(updated.registration_name(), some(eq("first")));
    verify_that!(updated.description(), some(eq("second")))
}
