//! The available attributes are listed, detailed and described after the server ended every idle session of the
//! tenant's database.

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

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding one Building with a height,
/// once the server has ended every session of the tenant's database while they sat idle (at least one), Retrieve
/// Available Attributes lists the height; once it has ended them again, Retrieve Details of Available Attributes names
/// the Building's type alone for the height; once it has ended them again, Retrieve Available Attribute Information of
/// the height counts one Entity
/// Clause: 5.7.8, 5.7.9, 5.7.10
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_dsc_att_9002_the_available_attributes_are_read_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let building_type = namespace.entity_type("Building")?;
    let height = namespace.attribute("height")?;
    let building = Entity::builder()
        .id(namespace.urn("Building", 1)?)
        .entity_type(building_type.clone())
        .property(height.clone(), 20)
        .build()?;
    tenant.entities().create(&building).send().await?.done()?;
    let any = tenant.with_accept(Accept::any());
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let attributes = any.attributes().list().send().await?;
    expect_that!(attributes.attribute_list, contains(eq(&height)));
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let details = any.attributes().list_details().send().await?;
    let detailed = details.iter().find(|item| item.attribute_name == height).or_fail()?;
    expect_that!(detailed.type_names.as_deref(), some(elements_are![eq(&building_type)]));
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let information = any.attributes().retrieve(&height).send().await?;
    expect_that!(information.attribute_count, some(eq(1)));
    Ok(())
}
