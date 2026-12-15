//! Of two updates making registrations exclusive on one Attribute at once, one is refused.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    namespace::Namespace,
    problem::{no_content, problem},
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

/// Pins: in a private tenant holding two inclusive registrations of `speed` on one Vehicle, of two Update Context
/// Source Registration requests each making one of them exclusive, the second sent while the first one's write is
/// uncommitted, one is answered 204 and the other 409 Conflict, and Retrieve Context Source Registration answers the
/// updated one exclusive and the refused one still inclusive
/// Clause: 4.3.6.3, 5.9.3.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_upd_9001_of_two_updates_making_registrations_exclusive_on_one_attribute_at_once_one_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let first_id = namespace.registration_id(1)?;
    let second_id = namespace.registration_id(2)?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&first_id).registration(&second_id);
    for id in [&first_id, &second_id] {
        tenant
            .registrations()
            .register(&speed.registration(id, RegistrationMode::Inclusive)?)
            .send()
            .await?;
    }
    let exclusive = RegistrationFragment::builder().mode(RegistrationMode::Exclusive).build()?;
    let writer = tenant.with_responses();
    let (first_answer, second_answer) = sent_while_uncommitted(&database, async { writer.registrations().update(&first_id, &exclusive).send().await }, async {
        writer.registrations().update(&second_id, &exclusive).send().await
    })
    .await?;
    let ((updated_id, updated), (refused_id, refused)) = if first_answer.answered_status() == Some(StatusCode::NO_CONTENT) {
        ((&first_id, &first_answer), (&second_id, &second_answer))
    } else {
        ((&second_id, &second_answer), (&first_id, &first_answer))
    };
    expect_that!(updated, no_content());
    expect_that!(refused, problem(StatusCode::CONFLICT, ErrorType::Conflict));
    let reader = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    expect_that!(
        reader.registrations().retrieve(updated_id).send().await?.mode(),
        some(eq(RegistrationMode::Exclusive))
    );
    verify_that!(
        reader.registrations().retrieve(refused_id).send().await?.mode(),
        some(eq(RegistrationMode::Inclusive))
    )
}
