//! An exclusive registration waiting on another past the acquire timeout is created.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    namespace::Namespace,
    problem::answered,
    tenant_management::database_of,
    uncommitted_race::sent_while_held,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::registration::RegistrationMode;
use std::time::Duration;

/// How long both writes are kept waiting: past the durable broker's `database.acquire_timeout`, the default five seconds.
const KEPT: Duration = Duration::from_secs(6);

/// Pins: in a private tenant, of two Register Context Source requests each of an exclusive registration of `speed` on
/// a Vehicle of its own, the second sent while the first one's write is uncommitted and kept waiting on it past the
/// broker's `database.acquire_timeout`, both are answered 201, and Retrieve Context Source Registration finds both
/// Clause: 5.9.2.4
/// Recorded: a registration write waiting for the claim lock another holds waits as for any lock, and is not answered
/// 503 as though the connection pool were saturated
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_cre_9016_an_exclusive_registration_waiting_on_another_past_the_acquire_timeout_is_created() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let first_id = namespace.registration_id(1)?;
    let second_id = namespace.registration_id(2)?;
    let first = ClaimedSpeed::of(&namespace)?.registration(&first_id, RegistrationMode::Exclusive)?;
    let second = ClaimedSpeed::of(&Namespace::fresh())?.registration(&second_id, RegistrationMode::Exclusive)?;
    let _registration_cleanup = Cleanup::of(&tenant).registration(&first_id).registration(&second_id);
    let writer = tenant.with_responses();
    let (first_answer, second_answer) = sent_while_held(
        &database,
        async { writer.registrations().register(&first).send().await },
        async { writer.registrations().register(&second).send().await },
        KEPT,
    )
    .await?;
    expect_that!(first_answer, answered(StatusCode::CREATED));
    expect_that!(second_answer, answered(StatusCode::CREATED));
    expect_that!(&writer.registrations().retrieve(&first_id).send().await, answered(StatusCode::OK));
    verify_that!(&writer.registrations().retrieve(&second_id).send().await, answered(StatusCode::OK))
}
