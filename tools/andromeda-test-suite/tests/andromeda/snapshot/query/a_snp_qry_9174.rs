//! A Snapshot and an Entity under it are read after the server ended every idle session of the tenant's database.

use andromeda_test_suite::{
    attribute_matcher::any_attribute,
    broker::{self, BrokerClient},
    broker_role::BrokerRole,
    entity_matcher::has_attribute,
    eventually::retried,
    namespace::Namespace,
    outcome::Done,
    server_backends::ServerBackends,
    tenant_management::databases_of,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    model::{Entity, NgsiLdMediaType},
    snapshot::{QueryDocument, Snapshot, SnapshotId, SnapshotStatus},
};

/// Retrieve Snapshot answers the Snapshot with status success.
async fn verify_succeeded(json: &BrokerClient, snapshot_id: &SnapshotId) -> Result<()> {
    let snapshot = json.snapshots().retrieve(snapshot_id).send().await?;
    verify_that!(snapshot.status(), eq("success".parse::<SnapshotStatus>()?))
}

/// Pins: in a private tenant of a broker reaching its PostgreSQL server directly holding a Vehicle with speed 7, a
/// Snapshot of the Vehicle type settles with status success; once the server has ended every session of the tenant's
/// database while they sat idle (at least one), Retrieve Snapshot answers status success; once it has ended them again,
/// Retrieve Entity under the Snapshot answers the Vehicle with speed 7
/// Clause: 5.16.1, 5.16.3, 5.5.15, 5.7.1
/// Tenant: private (the subject is the sessions of a whole tenant database)
/// Recorded: Andromeda deployment, not v1.9.1: a read takes an idle database session without probing it first, and
/// runs once more on a probed one when the session turns out to have ended
#[gtest]
#[tokio::test]
async fn a_snp_qry_9174_a_snapshot_and_its_entity_are_read_after_the_server_ended_the_tenants_idle_sessions() -> Result<()> {
    let namespace = Namespace::fresh();
    let durable = broker::client(BrokerRole::Durable)?;
    let tenant = broker::private_tenant(&durable, &namespace).await?;
    let vehicle_id = namespace.urn("Vehicle", 1)?;
    let vehicle_type = namespace.entity_type("Vehicle")?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    let vehicle = Entity::builder()
        .id(vehicle_id.clone())
        .entity_type(vehicle_type.clone())
        .property("speed", 7)
        .build()?;
    tenant.entities().create(&vehicle).send().await?.done()?;
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .query(QueryDocument::builder().entities([vehicle_type.as_str()]).build()?)
        .build()?;
    tenant.snapshots().create(&snapshot).send().await?;
    let json = tenant.with_accept(Accept::new(NgsiLdMediaType::Json));
    retried(async || verify_succeeded(&json, &snapshot_id).await).await?;
    let databases = databases_of(&durable, [&namespace.tenant()?]).await?;
    let backends = ServerBackends::of(BrokerRole::Durable)?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    verify_succeeded(&json, &snapshot_id).await?;
    expect_that!(backends.terminate(&databases).await?, gt(0));
    let captured = json.on_snapshot(&snapshot_id).entities().retrieve(&vehicle_id).send().await?;
    expect_that!(captured.body(), has_attribute("speed", any_attribute().value(7)));
    tenant.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
