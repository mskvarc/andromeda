//! Retrieve Entity answers its Entity after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    entity_matcher::has_attribute,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Done,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityId, NgsiLdMediaType},
};

/// Retrieve Entity of the Building answers it with its height of 20.
async fn verify_building(json: &BrokerClient, building_id: &EntityId) -> Result<()> {
    let retrieved = json.entities().retrieve(building_id).send().await?;
    verify_that!(retrieved.body(), all!(has_id(building_id), has_attribute("height", any_attribute().value(20))))
}

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, Retrieve Entity answers 200 with a
/// Building of height 20; once the server has ended every session of the tenant's database while they sat idle (at
/// least one), the same retrieval answers 200 with the same Building and height 20
/// Clause: 5.7.1
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_ent_ret_9043_retrieve_entity_answers_its_entity_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let building_id = namespace.urn("Building", 1)?;
    let building = Entity::builder()
        .id(building_id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .property("height", 20)
        .build()?;
    tenant.entities().create(&building).send().await?.done()?;
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    verify_building(&json, &building_id).await?;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let ended = ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?;
    expect_that!(ended, gt(0));
    verify_building(&json, &building_id).await
}
