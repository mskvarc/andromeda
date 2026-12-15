//! Of an exclusive and a redirect registration of one Attribute written at once, one is refused.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    namespace::Namespace,
    problem::{answered, problem},
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{model::ErrorType, registration::RegistrationMode};

/// Pins: in a private tenant, of a Register Context Source request of an exclusive registration of `speed` on one
/// Vehicle and one of a redirect registration naming that Vehicle's id and `speed`, the second sent while the first
/// one's write is uncommitted, one is answered 201 and the other 409 Conflict, and Retrieve Context Source
/// Registration finds the one created and not the other
/// Clause: 4.3.6.3, 5.9.2.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_cre_9011_of_an_exclusive_and_a_redirect_registration_of_one_attribute_written_at_once_one_is_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let first_id = namespace.registration_id(1)?;
    let second_id = namespace.registration_id(2)?;
    let first = speed.registration(&first_id, RegistrationMode::Exclusive)?;
    let second = speed.registration(&second_id, RegistrationMode::Redirect)?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&first_id).registration(&second_id);
    let writer = tenant.with_responses();
    let (first_answer, second_answer) = sent_while_uncommitted(&database, async { writer.registrations().register(&first).send().await }, async {
        writer.registrations().register(&second).send().await
    })
    .await?;
    let ((created_id, created), (refused_id, refused)) = if first_answer.answered_status() == Some(StatusCode::CREATED) {
        ((&first_id, &first_answer), (&second_id, &second_answer))
    } else {
        ((&second_id, &second_answer), (&first_id, &first_answer))
    };
    expect_that!(created, answered(StatusCode::CREATED));
    expect_that!(refused, problem(StatusCode::CONFLICT, ErrorType::Conflict));
    expect_that!(&writer.registrations().retrieve(created_id).send().await, answered(StatusCode::OK));
    verify_that!(&writer.registrations().retrieve(refused_id).send().await, answered(StatusCode::NOT_FOUND))
}
