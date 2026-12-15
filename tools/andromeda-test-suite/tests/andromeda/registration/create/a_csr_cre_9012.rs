//! Two inclusive registrations of one Attribute written at once are both created.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    namespace::Namespace,
    problem::answered,
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::registration::RegistrationMode;

/// Pins: in a private tenant, two Register Context Source requests each of an inclusive registration of `speed` on one
/// Vehicle, the second sent while the first one's write is uncommitted, are both answered 201, and Retrieve Context
/// Source Registration finds both
/// Clause: 4.3.6.2, 5.9.2.4
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_cre_9012_two_inclusive_registrations_of_one_attribute_written_at_once_are_both_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let first_id = namespace.registration_id(1)?;
    let second_id = namespace.registration_id(2)?;
    let first = speed.registration(&first_id, RegistrationMode::Inclusive)?;
    let second = speed.registration(&second_id, RegistrationMode::Inclusive)?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&first_id).registration(&second_id);
    let writer = tenant.with_responses();
    let (first_answer, second_answer) = sent_while_uncommitted(&database, async { writer.registrations().register(&first).send().await }, async {
        writer.registrations().register(&second).send().await
    })
    .await?;
    expect_that!(&first_answer, answered(StatusCode::CREATED));
    expect_that!(&second_answer, answered(StatusCode::CREATED));
    expect_that!(&writer.registrations().retrieve(&first_id).send().await, answered(StatusCode::OK));
    verify_that!(&writer.registrations().retrieve(&second_id).send().await, answered(StatusCode::OK))
}
