//! Query Temporal Evolution answers its Entities after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    identity_matcher::has_id,
    namespace::Namespace,
    outcome::Upserted,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{NgsiLdMediaType, Property, evolution::TemporalEntity},
    query::temporal_query,
};

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding two Cars with one speed
/// instance each, once the server has ended every session of the tenant's database while they sat idle (at least one),
/// Query Temporal Evolution of Entities of the Car type after 2026-01-01 answers both Cars
/// Clause: 5.7.4
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_tmp_qry_9100_query_temporal_evolution_answers_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let car_type = namespace.entity_type("Car")?;
    let car_ids = [namespace.urn("Car", 1)?, namespace.urn("Car", 2)?];
    for (speed, car_id) in (40..).zip(&car_ids) {
        let car = TemporalEntity::builder()
            .id(car_id.clone())
            .entity_type(car_type.clone())
            .property("speed", Property::builder(speed).observed_at("2026-03-01T10:00:00Z".parse()?))
            .build()?;
        tenant.temporal().create_or_update(&car).send().await?.created()?;
    }
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    expect_that!(ServerBackends::of(BrokerRole::Durable)?.terminate(&databases).await?, gt(0));
    let page = tenant
        .with_accept(Accept::new(NgsiLdMediaType::Json))
        .temporal()
        .query(temporal_query::after("2026-01-01T00:00:00Z".parse()?))
        .entity_type(&car_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(2)));
    expect_that!(page.items(), contains(has_id(&car_ids[0])));
    expect_that!(page.items(), contains(has_id(&car_ids[1])));
    Ok(())
}
