//! A redirect registration of a type and a Create Entity of that type written at once leave the broker holding the
//! Entity only when the registration is refused.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    namespace::Namespace,
    problem::{answered, problem, service_unavailable},
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    model::{Entity, ErrorType},
    query::Locality,
    registration::RegistrationMode,
};

/// Pins: in a private tenant holding no Vehicle, of a Register Context Source request of a redirect registration of the
/// type Vehicle and a Create Entity request of the Vehicle `race` with `speed`, the second sent while the first one's
/// write is uncommitted, either the registration is answered 409 Conflict, the Create 201 and Retrieve Entity with
/// `local=true` answers 200, or the registration is answered 201, the Create 503 and Retrieve Entity with `local=true`
/// answers 404
/// Clause: 4.3.6.3, 5.9.2.4
/// Recorded: Andromeda implementation, not v1.9.1: a write that a registration written while it ran claims part of is
/// answered 503 Service Unavailable, writes nothing locally and may be sent again
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_cre_9014_a_redirect_registration_and_a_create_of_its_type_at_once_leave_the_entity_held_only_if_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let registration_id = namespace.registration_id(1)?;
    let registration = speed.type_registration(&registration_id, RegistrationMode::Redirect)?;
    let _cleanup = Cleanup::of(&tenant).registration(&registration_id).entity(speed.vehicle());
    let vehicle = Entity::builder()
        .id(speed.vehicle().clone())
        .entity_type(speed.vehicle_type().clone())
        .property("speed", 80)
        .build()?;
    let writer = tenant.with_responses();
    let (registered, created) = sent_while_uncommitted(&database, async { writer.registrations().register(&registration).send().await }, async {
        writer.entities().create(&vehicle).send().await
    })
    .await?;
    let held = writer.entities().retrieve(speed.vehicle()).locality(Locality::Local).send().await;
    match registered.answered_status() {
        Some(StatusCode::CREATED) => {
            expect_that!(created, problem(StatusCode::SERVICE_UNAVAILABLE, service_unavailable()));
            verify_that!(held, answered(StatusCode::NOT_FOUND))
        }
        Some(StatusCode::CONFLICT) => {
            expect_that!(registered, problem(StatusCode::CONFLICT, ErrorType::Conflict));
            expect_that!(created, answered(StatusCode::CREATED));
            verify_that!(held, answered(StatusCode::OK))
        }
        other => fail!("the registration is answered 201 or 409, not {other:?}"),
    }
}
