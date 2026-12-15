//! An exclusive registration of another Entity written beside an Append leaves the Append to land.

use andromeda_test_suite::{
    attribute_matcher::property,
    broker,
    broker_role::BrokerRole,
    claimed_speed::ClaimedSpeed,
    cleanup::Cleanup,
    entity_matcher::has_attribute,
    namespace::Namespace,
    problem::answered,
    tenant_management::database_of,
    uncommitted_race::sent_while_uncommitted,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, NgsiLdMediaType},
    query::Locality,
    registration::RegistrationMode,
};

/// Pins: in a private tenant holding the Vehicle `race` without `speed`, of a Register Context Source request of an
/// exclusive registration of another Vehicle's `speed` and an Append Entity Attributes request of `speed` to `race`, the
/// second sent while the first one's write is uncommitted, the registration is answered 201, the Append 204, and
/// Retrieve Entity with `local=true` finds `race` holding `speed`
/// Clause: 4.3.6.3, 5.6.3.4, 5.9.2.4
/// Recorded: a registration claiming nothing the Append stores leaves the Append as its forwarding chose it, though the
/// registration committed after the Append chose its registrations
/// Tenant: private (the subject waits on the context source change clock of a whole tenant database)
#[gtest]
#[tokio::test]
async fn a_csr_cre_9015_an_exclusive_registration_of_another_entity_and_an_append_at_once_both_land() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let database = database_of(&durable, &namespace.tenant()?).await?;
    let speed = ClaimedSpeed::of(&namespace)?;
    let elsewhere = ClaimedSpeed::of(&Namespace::fresh())?;
    let registration_id = namespace.registration_id(1)?;
    let registration = elsewhere.registration(&registration_id, RegistrationMode::Exclusive)?;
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
    expect_that!(registered, answered(StatusCode::CREATED));
    expect_that!(appended, answered(StatusCode::NO_CONTENT));
    let held = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .entities()
        .retrieve(speed.vehicle())
        .locality(Locality::Local)
        .send()
        .await?;
    verify_that!(held.body(), has_attribute("speed", property().value(80)))
}
