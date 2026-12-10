//! Entity writes succeed after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker,
    broker_role::BrokerRole,
    entity_matcher::has_attribute,
    namespace::Namespace,
    problem::{answered, problem},
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, EntityFragment, ErrorType, NgsiLdMediaType},
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, once the server has ended every
/// session of the tenant's database while they sat idle (at least one), Create Entity of a Building answers 201; once
/// it has ended them again, Update Attributes of its height to 30 answers 204, and Retrieve Entity answers the Building
/// with height 30
/// Clause: 5.6.1, 5.6.2, 5.7.1
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a transaction begins on an idle database session without probing it
/// first, and begins once more on a probed one when its `BEGIN` finds the session ended
#[gtest]
#[tokio::test]
async fn a_ent_cre_9071_entity_writes_succeed_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    let building_id = namespace.urn("Building", 1)?;
    // The retrieval leaves the tenant's pool holding idle sessions for the server to end.
    let absent = json.with_responses().entities().retrieve(&building_id).send().await;
    expect_that!(&absent, problem(StatusCode::NOT_FOUND, ErrorType::ResourceNotFound));
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let building = Entity::builder()
        .id(building_id.clone())
        .entity_type(namespace.entity_type("Building")?)
        .property("height", 20)
        .build()?;
    let created = tenant.with_responses().entities().create(&building).send().await;
    expect_that!(&created, answered(StatusCode::CREATED));
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let fragment = EntityFragment::builder().property("height", 30).build()?;
    let updated = tenant.with_responses().entities().update_attributes(&building_id, &fragment).send().await;
    expect_that!(&updated, answered(StatusCode::NO_CONTENT));
    let retrieved = json.entities().retrieve(&building_id).send().await?;
    expect_that!(retrieved.body(), has_attribute("height", any_attribute().value(30)));
    Ok(())
}
