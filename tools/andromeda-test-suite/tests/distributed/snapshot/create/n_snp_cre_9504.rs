//! A temporal capture reduces what a source answered to its pick.

use andromeda_test_suite::{
    broker,
    broker_role::BrokerRole,
    cleanup::Cleanup,
    namespace::Namespace,
    outcome::Upserted,
    peer_role::PeerRole,
    projected_rooms::room,
    snapshot_capture::await_status,
};
use googletest::prelude::*;
use ngsi_ld::{
    http::headers::Accept,
    query::{
        projection::Projection,
        temporal_query::{self, TemporalQuery},
    },
    registration::{CSourceRegistration, DistributedOperation, EntityInfo, RegistrationInfo, RegistrationMode},
    snapshot::{QueryDocument, SettledStatus, Snapshot, SnapshotId, SnapshotStatus},
};

/// Pins: A Snapshot whose one temporal query by type picks `id`, `type` and temperature, over an inclusive registration
/// of peer broker B, captures the Room broker A holds and the Room broker B holds, each with temperature and without
/// humidity and name
/// Clause: 5.16.1.4, 5.7.4.4, 5.7.4.5, 4.21, 4.3.6
#[gtest]
#[tokio::test]
async fn n_snp_cre_9504_a_temporal_capture_reduces_what_a_source_answered_to_its_pick() -> Result<()> {
    let namespace = Namespace::fresh();
    let broker = broker::front()?;
    let broker_b = broker::client(BrokerRole::B)?;
    let room_type = namespace.entity_type("Room")?;
    let snapshot_id = format!("urn:ngsi-ld:Snapshot:{namespace}-1").parse::<SnapshotId>()?;
    for (holder, suffix) in [(&broker, 1), (&broker_b, 2)] {
        let evolution = room(&namespace.urn("Room", suffix)?, &room_type, 21, 40)?;
        holder.temporal().create_or_update(&evolution).send().await?.created()?;
    }
    let registration_id = namespace.registration_id(1)?;
    let registration = CSourceRegistration::builder(broker::peer(PeerRole::B)?)
        .id(registration_id.clone())
        .information([RegistrationInfo::builder()
            .entities([EntityInfo::new(room_type.clone()).with_id_pattern(namespace.id_pattern("Room")?)])
            .build()?])
        .mode(RegistrationMode::Inclusive)
        .operations([DistributedOperation::QueryTemporal])
        .build()?;
    broker.registrations().register(&registration).send().await?;
    // Registrations are deleted when the test ends: a forward to one left behind fails at its endpoint, and the
    // cooldown that opens there holds back a later test's registration naming the same endpoint.
    let _registration_cleanup = Cleanup::of(&broker).registration(&registration_id);
    let snapshot = Snapshot::builder()
        .id(snapshot_id.clone())
        .temporal_query(
            QueryDocument::temporal_builder(TemporalQuery::after("2026-11-06T00:00:00Z".parse()?))
                .entities([room_type.as_str()])
                .pick("id,type,temperature".parse::<Projection>()?)
                .build()?,
        )
        .build()?;
    broker.snapshots().create(&snapshot).send().await?;
    await_status(&broker, &snapshot_id, SnapshotStatus::Settled(SettledStatus::Success)).await?;
    let page = broker
        .with_accept(Accept::any())
        .on_snapshot(&snapshot_id)
        .temporal()
        .query(temporal_query::after("2026-11-06T00:00:00Z".parse()?))
        .entity_type(&room_type)
        .send()
        .await?;
    expect_that!(page.items(), len(eq(2)));
    for captured in page.items() {
        let names: Vec<&str> = captured.attributes.iter().map(|(name, _)| name.as_ref()).collect();
        expect_that!(names, elements_are![eq(&"temperature")]);
    }
    broker.snapshots().delete(&snapshot_id).send().await?;
    Ok(())
}
