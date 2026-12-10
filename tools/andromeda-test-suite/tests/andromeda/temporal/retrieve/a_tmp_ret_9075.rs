//! Temporal reads and writes succeed after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    evolution_matcher::has_evolution,
    namespace::Namespace,
    outcome::Upserted,
    problem::answered,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use http::StatusCode;
use ngsi_ld::{
    http::headers::Accept,
    model::{EntityId, NgsiLdMediaType, Property, evolution::TemporalEntity},
};

/// Retrieve Temporal Evolution of the Car answers `instances` instances of its speed.
async fn verify_speed_instances(json: &BrokerClient, car_id: &EntityId, instances: usize) -> Result<()> {
    let retrieved = json.temporal().retrieve(car_id).send().await?;
    verify_that!(retrieved.body(), has_evolution("speed", len(eq(instances))))
}

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly, Retrieve Temporal Evolution of a Car
/// created with two speed instances answers both; once the server has ended every session of the tenant's database
/// while they sat idle (at least one), it answers both again; once it has ended them again, Add Attributes of a third
/// speed instance answers 204, and Retrieve Temporal Evolution answers three
/// Clause: 5.6.11, 5.6.12, 5.7.3
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first and runs
/// once more on a probed one when the session turns out to have ended, and a transaction begins once more on a probed
/// one when its `BEGIN` finds the session ended
#[gtest]
#[tokio::test]
async fn a_tmp_ret_9075_temporal_reads_and_writes_succeed_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let car_id = namespace.urn("Car", 1)?;
    let car_type = namespace.entity_type("Car")?;
    let car = TemporalEntity::builder()
        .id(car_id.clone())
        .entity_type(car_type.clone())
        .property("speed", Property::builder(40).observed_at("2026-03-01T10:00:00Z".parse()?))
        .property("speed", Property::builder(50).observed_at("2026-03-01T11:00:00Z".parse()?))
        .build()?;
    tenant.temporal().create_or_update(&car).send().await?.created()?;
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    verify_speed_instances(&json, &car_id, 2).await?;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    verify_speed_instances(&json, &car_id, 2).await?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let instances = TemporalEntity::builder()
        .id(car_id.clone())
        .entity_type(car_type)
        .property("speed", Property::builder(60).observed_at("2026-03-01T12:00:00Z".parse()?))
        .build()?
        .attributes;
    let added = tenant.with_responses().temporal().add_attributes(&car_id, &instances).send().await;
    expect_that!(&added, answered(StatusCode::NO_CONTENT));
    verify_speed_instances(&json, &car_id, 3).await
}
