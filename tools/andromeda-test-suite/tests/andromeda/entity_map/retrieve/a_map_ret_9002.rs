//! An `EntityMap` is retrieved after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    namespace::Namespace,
    outcome::Done,
    received_status::ExpectedStatus,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{http::headers::Accept, model::Entity};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding a Vehicle, Create `EntityMap`
/// of the Vehicle type answers 201; once the server has ended every session of the tenant's database while they sat
/// idle (at least one), Retrieve `EntityMap` answers the map with its id, mapping the Vehicle
/// Clause: 5.14.4, 5.14.1
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_map_ret_9002_an_entity_map_is_retrieved_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 10)
        .build()?;
    tenant.entities().create(&vehicle).send().await?.done()?;
    let created = tenant
        .with_heads()
        .with_accept(Accept::any())
        .entity_maps()
        .create()
        .entity_type(&vehicle_type)
        .send()
        .await?
        .expecting(StatusCode::CREATED)?;
    let map_id = &created.body().id;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    expect_that!(ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?, gt(0));
    let map = tenant.with_accept(Accept::any()).entity_maps().retrieve(map_id).send().await?;
    expect_that!(&map.id, eq(map_id));
    expect_that!(map.entity_map.get(&vehicle_id), some(anything()));
    Ok(())
}
