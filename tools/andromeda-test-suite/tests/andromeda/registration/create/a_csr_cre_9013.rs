//! An exclusive registration of an Attribute and an Append of that Attribute written at once leave the broker holding
//! it only when the registration is refused.

use andromeda_test_suite::{
    answered_status::AnsweredStatus,
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    entity_matcher::{has_attribute, lacks_attribute},
    namespace::Namespace,
    problem::{answered, problem, service_unavailable},
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, ErrorType, NgsiLdMediaType},
    query::Locality,
    registration::RegistrationMode,
};

/// Pins: in a private tenant holding the Vehicle `race` without `speed`, of a Register Context Source request of an
/// exclusive registration of that Vehicle's `speed` and an Append Entity Attributes request of `speed` to it, the second
/// sent while the first one's write is uncommitted, either the registration is answered 409 Conflict, the Append 204
/// and Retrieve Entity with `local=true` finds `speed`, or the registration is answered 201, the Append 503 and
/// Retrieve Entity with `local=true` finds no `speed`
/// Clause: 4.3.6.3, 5.9.2.4
/// Recorded: Andromeda implementation, not v1.9.1: a write that a registration written while it ran claims part of is
/// answered 503 Service Unavailable, writes nothing locally and may be sent again
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_cre_9013_an_exclusive_registration_and_an_append_of_its_attribute_at_once_leave_it_held_only_if_refused() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let registration_id = namespace.registration_id(1)?;
    let registration = speed.registration(&registration_id, RegistrationMode::Exclusive)?;
    let _cleanup = Cleanup::of(&tenant).registration(&registration_id).entity(speed.vehicle());
    let vehicle = Entity::builder()
        .id(speed.vehicle().clone())
        .entity_type(speed.vehicle_type().clone())
        .build()?;
    tenant.entities().create(&vehicle).send().await?;
    let fragment = EntityFragment::builder().property("speed", 80).build()?;
    let writer = tenant.with_responses();
    let (registered, appended) = sent_while_uncommitted(&database, async { writer.registrations().register(&registration).send().await }, async {
        writer.entities().append_attributes(speed.vehicle(), &fragment).send().await
    })
    .await?;
    let held = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(speed.vehicle())
        .locality(Locality::Local)
        .send()
        .await?;
    match registered.answered_status() {
        Some(StatusCode::CREATED) => {
            expect_that!(appended, problem(StatusCode::SERVICE_UNAVAILABLE, service_unavailable()));
            verify_that!(held.body(), lacks_attribute("speed"))
        }
        Some(StatusCode::CONFLICT) => {
            expect_that!(registered, problem(StatusCode::CONFLICT, ErrorType::Conflict));
            expect_that!(appended, answered(StatusCode::NO_CONTENT));
            verify_that!(held.body(), has_attribute("speed", any_attribute()))
        }
        other => fail!("the registration is answered 201 or 409, not {other:?}"),
    }
}
