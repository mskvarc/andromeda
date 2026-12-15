//! Of a registration and an update claiming one Attribute at once, one is refused.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    namespace::Namespace,
    problem::{answered, no_content, problem},
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{ErrorType, NgsiLdMediaType},
    registration::{RegistrationFragment, RegistrationMode},
};

/// Pins: in a private tenant holding an inclusive registration of `speed` on one Vehicle, of a Register Context Source
/// request of an exclusive registration of that `speed` and an Update Context Source Registration request making the
/// held one exclusive, the second sent while the first one's write is uncommitted, one succeeds and the other is
/// answered 409 Conflict: either the registration is created and the held one reads back inclusive, or the held one
/// reads back exclusive and the registration is not found
/// Clause: 4.3.6.3, 5.9.2.4, 5.9.3.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_upd_9002_of_a_registration_and_an_update_claiming_one_attribute_at_once_one_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let created_id = namespace.registration_id("created")?;
    let held_id = namespace.registration_id("held")?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&created_id).registration(&held_id);
    tenant
        .registrations()
        .register(&speed.registration(&held_id, RegistrationMode::Inclusive)?)
        .send()
        .await?;
    let created = speed.registration(&created_id, RegistrationMode::Exclusive)?;
    let exclusive = RegistrationFragment::builder().mode(RegistrationMode::Exclusive).build()?;
    let writer = tenant.with_responses();
    let (create_answer, update_answer) = sent_while_uncommitted(&database, async { writer.registrations().register(&created).send().await }, async {
        writer.registrations().update(&held_id, &exclusive).send().await
    })
    .await?;
    let reader = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    if create_answer.answered_status() == Some(StatusCode::CREATED) {
        expect_that!(&update_answer, problem(StatusCode::CONFLICT, ErrorType::Conflict));
        expect_that!(&writer.registrations().retrieve(&created_id).send().await, answered(StatusCode::OK));
        verify_that!(
            reader.registrations().retrieve(&held_id).send().await?.mode(),
            some(eq(RegistrationMode::Inclusive))
        )
    } else {
        expect_that!(&create_answer, problem(StatusCode::CONFLICT, ErrorType::Conflict));
        expect_that!(&update_answer, no_content());
        expect_that!(&writer.registrations().retrieve(&created_id).send().await, answered(StatusCode::NOT_FOUND));
        verify_that!(
            reader.registrations().retrieve(&held_id).send().await?.mode(),
            some(eq(RegistrationMode::Exclusive))
        )
    }
}
