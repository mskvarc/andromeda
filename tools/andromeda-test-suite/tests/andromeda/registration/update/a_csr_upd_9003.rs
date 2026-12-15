//! An update making a registration exclusive on an Attribute and an Append of that Attribute written at once leave
//! the broker holding it only when the update is refused.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    problem::{no_content, problem, service_unavailable},
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, ErrorType, NgsiLdMediaType},
    query::Locality,
    registration::{RegistrationFragment, RegistrationMode},
};

/// Pins: in a private tenant holding the Vehicle `race` without `speed` and an inclusive registration of that
/// Vehicle's `speed`, of an Update Context Source Registration request making it exclusive and an Append Entity
/// Attributes request of `speed` to the Vehicle, the second sent while the first one's write is uncommitted, either the
/// update is answered 409 Conflict and Retrieve Entity with `local=true` finds `speed`, or the update is answered 204,
/// the Append 503 and Retrieve Entity with `local=true` finds no `speed`
/// Clause: 4.3.6.3, 5.9.3.4
/// Recorded: Andromeda implementation, not v1.9.1: a write that a registration written while it ran claims part of is
/// answered 503 Service Unavailable, writes nothing locally and may be sent again
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_upd_9003_an_update_making_a_registration_exclusive_and_an_append_at_once_leave_it_held_only_if_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let registration_id = namespace.registration_id(1)?;
    let _cleanup = Cleanup::of(&tenant).registration(&registration_id).entity(speed.vehicle());
    let vehicle = Entity::builder()
        .id(speed.vehicle().clone())
        .entity_type(speed.vehicle_type().clone())
        .build()?;
    tenant.entities().create(&vehicle).send().await?;
    tenant
        .registrations()
        .register(&speed.registration(&registration_id, RegistrationMode::Inclusive)?)
        .send()
        .await?;
    let exclusive = RegistrationFragment::builder().mode(RegistrationMode::Exclusive).build()?;
    let fragment = EntityFragment::builder().property("speed", 80).build()?;
    let writer = tenant.with_responses();
    let (updated, appended) = sent_while_uncommitted(
        &database,
        async { writer.registrations().update(&registration_id, &exclusive).send().await },
        async { writer.entities().append_attributes(speed.vehicle(), &fragment).send().await },
    )
    .await?;
    let held = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(speed.vehicle())
        .locality(Locality::Local)
        .send()
        .await?;
    match updated.answered_status() {
        Some(StatusCode::NO_CONTENT) => {
            expect_that!(updated, no_content());
            expect_that!(appended, problem(StatusCode::SERVICE_UNAVAILABLE, service_unavailable()));
            verify_that!(held.body(), lacks_attribute("speed"))
        }
        Some(StatusCode::CONFLICT) => {
            expect_that!(updated, problem(StatusCode::CONFLICT, ErrorType::Conflict));
            verify_that!(held.body(), has_attribute("speed", any_attribute()))
        }
        other => fail!("the update is answered 204 or 409, not {other:?}"),
    }
}
