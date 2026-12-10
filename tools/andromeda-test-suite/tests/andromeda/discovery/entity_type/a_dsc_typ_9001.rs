//! The available entity types are listed after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    namespace::Namespace,
    outcome::Done,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{http::headers::Accept, model::Entity};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding one Building, once the server
/// has ended every session of the tenant's database while they sat idle (at least one), Retrieve Available Entity
/// Types lists the Building's type
/// Clause: 5.7.5
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_dsc_typ_9001_the_available_entity_types_are_listed_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let building_type = namespace.entity_type("Building")?;
    let building = Entity::builder()
        .id(namespace.urn("Building", 1)?)
        .entity_type(building_type.clone())
        .property("height", 20)
        .build()?;
    tenant.entities().create(&building).send().await?.done()?;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let ended = ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?;
    expect_that!(ended, gt(0));
    let types = tenant.with_accept(Accept::any()).entity_types().list().send().await?;
    expect_that!(types.type_list, contains(eq(&building_type)));
    Ok(())
}
